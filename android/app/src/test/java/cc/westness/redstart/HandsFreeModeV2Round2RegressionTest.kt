package cc.westness.redstart

import android.Manifest
import android.app.Application
import android.content.ComponentName
import android.content.IntentFilter
import android.os.Bundle
import android.os.Looper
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
import uniffi.redstart_core.AgentCapabilitiesInfo
import uniffi.redstart_core.ElicitationFieldInfo
import uniffi.redstart_core.ElicitationOptionInfo
import uniffi.redstart_core.PermissionOption
import uniffi.redstart_core.UserQuestionInfo
import uniffi.redstart_core.UserQuestionOptionInfo
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicInteger
import java.util.concurrent.atomic.AtomicLong

@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
class HandsFreeModeV2Round2RegressionTest {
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
    }

    private fun registerFakeRecognitionService(app: Application) {
        val component = ComponentName("com.example.speech", "com.example.speech.FakeRecognitionService")
        val pm = shadowOf(app.packageManager)
        pm.addServiceIfNotPresent(component)
        pm.addIntentFilterForService(component, IntentFilter(RecognitionService.SERVICE_INTERFACE))
    }

    @Test
    fun pausedUnannouncedPermissionTapAnnouncesInsteadOfBypassingToComposerReply() {
        val app = ApplicationProvider.getApplicationContext<Application>()
        shadowOf(app).grantPermissions(Manifest.permission.RECORD_AUDIO)
        registerFakeRecognitionService(app)
        val scope = TestScope(StandardTestDispatcher())
        val earcons = FakeEarconSink()
        val bargeIn = FakeBargeInController()
        val resolvedPerms = mutableListOf<ULong>()
        val sentPrompts = mutableListOf<String>()
        val allowAlways = PermissionOption("always", "Allow always", "allow_always")
        val allowOnce = PermissionOption("once", "Allow once", "allow_once")
        val deny = PermissionOption("deny", "Deny", "reject_once")
        val permQuestion = TimelineItem.Permission(
            id = "p-q-1",
            requestId = 101uL,
            title = "Deploy to production?",
            options = listOf(allowAlways, allowOnce, deny),
            questions = listOf(
                UserQuestionInfo(
                    question = "Deploy to production?",
                    header = null,
                    options = listOf(UserQuestionOptionInfo("Staging", null), UserQuestionOptionInfo("Prod", null)),
                    multiSelect = false,
                ),
            ),
        )
        // Defense-in-depth: composer reply helper must prefer allow_once over allow_always even when allow_always is first.
        val composerReply = ElicitationReplyHelper.resolveComposerReply(
            items = listOf(permQuestion),
            trimmed = "Staging",
            images = emptyList(),
            resources = emptyList(),
            audioClip = null,
        ) as ComposerQuestionReply.PermissionAnswer
        assertEquals(allowOnce, composerReply.option)

        val state = MutableStateFlow(
            RedstartUiState(
                isConnected = true,
                sessionId = "sess-paused-perm",
                isGenerating = true,
                voiceRepliesEnabled = true,
                handsFreeEnabled = true,
                pttAutoSendEnabled = true,
                isHandsFreeMode = true,
                handsFreeModePaused = true,
                items = listOf(permQuestion),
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
            // Arrived while paused -> skipped announcement.
            coordinator.syncHandsFreeModeState(checkInteractiveItems = true)
            assertEquals(0, earcons.played.count { it == HandsFreeEarcon.NEEDS_INPUT })
            assertFalse(voice.hasActiveSpeech())

            // Tapping canvas/mic while paused with unannounced permission must unpause and announce first, NOT open mic!
            coordinator.onHandsFreeModeTap(allowCancelTurn = true)
            ShadowLooper.idleMainLooper()
            assertFalse("Tap on unannounced interactive item must unpause", state.value.handsFreeModePaused)
            assertFalse("Tap must announce item before opening mic", state.value.isListening)
            assertEquals(1, earcons.played.count { it == HandsFreeEarcon.NEEDS_INPUT })
            assertTrue("Expected TTS announcement of pending permission", voice.hasActiveSpeech())
            assertTrue(resolvedPerms.isEmpty())
            assertTrue(sentPrompts.isEmpty())
        } finally {
            coordinator.release()
            voice.release()
            TurnActionBridge.resetForTest(defaultForeground = false)
        }
    }

    @Test
    fun concurrentPermissionArrivalBeforeSyncDropsTranscriptAndAnnouncesInsteadOfSendingPrompt() {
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
                sessionId = "sess-race-unannounced",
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
            coordinator.startPushToTalk(allowRawAudio = false, continuousUntilStopped = false, keepListeningOnSilence = true)
            ShadowLooper.idleMainLooper()
            assertTrue(state.value.isListening)
            val shadowRec = shadowOf(ShadowSpeechRecognizer.getLatestSpeechRecognizer())
            assertNotNull(shadowRec)

            // Insert new permission into items BEFORE syncHandsFreeModeState(checkInteractiveItems = true) runs.
            val perm = TimelineItem.Permission(
                id = "p-unannounced",
                requestId = 202uL,
                title = "Drop staging DB",
                options = listOf(PermissionOption("once", "Allow once", "allow_once"), PermissionOption("deny", "Deny", "reject_once")),
                questions = listOf(
                    UserQuestionInfo("Confirm drop?", null, listOf(UserQuestionOptionInfo("Yes", null)), multiSelect = false),
                ),
            )
            state.update { it.copy(isGenerating = true, items = listOf(perm)) }

            // Speech finalizes during the window before syncHandsFreeModeState -> must drop transcript & announce permission!
            shadowRec.triggerOnResults(
                Bundle().apply {
                    putStringArrayList(SpeechRecognizer.RESULTS_RECOGNITION, arrayListOf("yes"))
                },
            )
            assertTrue("Must never auto-approve unannounced permission", resolvedPerms.isEmpty())
            assertTrue("Must never fall through to onSendPrompt while interactive item is unresolved", sentPrompts.isEmpty())
            assertEquals("Must announce the unannounced permission", 1, earcons.played.count { it == HandsFreeEarcon.NEEDS_INPUT })
        } finally {
            coordinator.release()
            voice.release()
            TurnActionBridge.resetForTest(defaultForeground = false)
        }
    }

    @Test
    fun findAllowOnceOptionRejectsPersistentOptionIdsAndBroadScopes() {
        val persistentOptions = listOf(
            PermissionOption("allow_always", "Allow for session", null),
            PermissionOption("allow_forever", "Allow forever", null),
            PermissionOption("allow_always", "Allow", null),
            PermissionOption("allow_all", "Allow all", "allow_all"),
            PermissionOption("allow_workspace", "Allow in workspace", null),
            PermissionOption("allow_project", "Allow for project", null),
            PermissionOption("auto_approve", "Auto approve", null),
            PermissionOption("remember_allow", "Remember approval", null),
            PermissionOption("allow_permanent", "Allow permanently", null),
        )
        for (opt in persistentOptions) {
            assertTrue("Expected persistent detection for $opt", HandsFreeVoiceSafety.isPersistentAllowOption(opt))
            assertNull("findAllowOnceOption must reject $opt", HandsFreeVoiceSafety.findAllowOnceOption(listOf(opt)))
        }

        // PermissionQuestion with only a persistent option (kind = null) must demote to ScreenOnly.
        val questionPersistentOnly = TimelineItem.Permission(
            id = "p-q-session",
            requestId = 303uL,
            title = "Choose environment",
            options = listOf(
                PermissionOption("allow_always", "Allow for session", null),
                PermissionOption("reject_once", "Cancel", null),
            ),
            questions = listOf(
                UserQuestionInfo("Target?", null, listOf(UserQuestionOptionInfo("Dev", null)), multiSelect = false),
            ),
        )
        assertTrue(HandsFreeVoiceElicitation.classify(questionPersistentOnly) is HandsFreeInteractivePlan.ScreenOnly)

        // Negative optionId must be detected even if kind is null and name is neutral.
        val hiddenDeny = PermissionOption("reject_once", "Ok", null)
        assertTrue(HandsFreeVoiceSafety.isNegativePermissionOption("", hiddenDeny.name, hiddenDeny.optionId))
        assertNull(HandsFreeVoiceSafety.findAllowOnceOption(listOf(hiddenDeny)))
        assertEquals(hiddenDeny, HandsFreeVoiceSafety.findDenyOption(listOf(hiddenDeny)))
    }

    @Test
    fun allowOnceUtteranceRejectsHesitantWildcardSpeechAndShortOptionPrefixes() {
        val allowOnce = PermissionOption("once", "Allow once", "allow_once")
        val allowAlways = PermissionOption("always", "Allow always", "allow_always")
        val deny = PermissionOption("deny", "Deny", "reject_once")
        val permPlan = HandsFreeVoiceElicitation.classify(
            TimelineItem.Permission("p-wild", 404uL, "Run rm -rf dist", listOf(allowOnce, allowAlways, deny)),
        ) as HandsFreeInteractivePlan.PermissionApproval

        val hesitantOrIncidental = listOf(
            "yes wait",
            "yes hold on",
            "allow what",
            "yes what did it say",
            "yes I shouldn't",
            "yes I won't",
            "yes I can't",
            "allow me to check on screen",
            "yes, take the next exit",
            "nah",
        )
        for (phrase in hesitantOrIncidental) {
            assertEquals(
                "Expected Unrecognized for '$phrase'",
                HandsFreeVoiceAnswer.Unrecognized,
                HandsFreeVoiceElicitation.parseVoiceAnswer(permPlan, phrase),
            )
        }

        for (valid in listOf("yes please", "allow it", "yes go ahead", "allow once", "allow this")) {
            val ans = HandsFreeVoiceElicitation.parseVoiceAnswer(permPlan, valid) as HandsFreeVoiceAnswer.ResolvePermission
            assertEquals("Expected allowOnce for '$valid'", allowOnce, ans.option)
        }

        // SingleChoiceQuestion must require >= 3 chars for prefix matching (no 1-char ASR noise auto-submit).
        val choicePlan = HandsFreeVoiceElicitation.classify(
            TimelineItem.Elicitation(
                id = "el-short",
                requestIdJson = "405",
                mode = "form",
                message = "Branch action",
                fields = listOf(
                    ElicitationFieldInfo(
                        name = "action",
                        title = "Action",
                        description = null,
                        fieldType = "enum",
                        required = true,
                        options = listOf(
                            ElicitationOptionInfo("delete", "Delete branch", null),
                            ElicitationOptionInfo("keep", "Keep branch", null),
                        ),
                        defaultValue = null,
                    ),
                ),
            ),
        ) as HandsFreeInteractivePlan.SingleChoiceQuestion

        assertEquals(HandsFreeVoiceAnswer.Unrecognized, HandsFreeVoiceElicitation.parseVoiceAnswer(choicePlan, "d"))
        assertEquals(HandsFreeVoiceAnswer.Unrecognized, HandsFreeVoiceElicitation.parseVoiceAnswer(choicePlan, "de"))
        val matched = HandsFreeVoiceElicitation.parseVoiceAnswer(choicePlan, "del") as HandsFreeVoiceAnswer.ResolveElicitation
        assertTrue(matched.contentJson?.contains("\"delete\"") == true)
    }

    @Test
    fun mediaButtonRespectsForegroundGuardAndNeverUsesRawAudioInHandsFreeMode() {
        val app = ApplicationProvider.getApplicationContext<Application>()
        shadowOf(app).grantPermissions(Manifest.permission.RECORD_AUDIO)
        registerFakeRecognitionService(app)
        val scope = TestScope(StandardTestDispatcher())
        val earcons = FakeEarconSink()
        val bargeIn = FakeBargeInController()
        val resolvedPerms = mutableListOf<ULong>()
        val sentPrompts = mutableListOf<String>()
        val allowOnce = PermissionOption("once", "Allow once", "allow_once")
        val deny = PermissionOption("deny", "Deny", "reject_once")
        val perm = TimelineItem.Permission("p-bt", 505uL, "Run build", listOf(allowOnce, deny))
        val state = MutableStateFlow(
            RedstartUiState(
                isConnected = true,
                sessionId = "sess-bt",
                isGenerating = true,
                voiceRepliesEnabled = true,
                handsFreeEnabled = true,
                pttAutoSendEnabled = true,
                mediaButtonEnabled = true,
                rawAudioPromptsEnabled = true,
                agentCapabilities = AgentCapabilitiesInfo(
                    imagePrompt = false,
                    audioPrompt = true,
                    embeddedContext = false,
                    loadSession = false,
                    listSessions = false,
                    resumeSession = false,
                    forkSession = false,
                    closeSession = false,
                ),
                isHandsFreeMode = true,
                items = listOf(perm),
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
                onResolvePermission = { reqId, _, _ -> resolvedPerms += reqId },
            ),
            earcons = earcons,
            bargeInMonitor = bargeIn,
        )
        TurnActionBridge.resetForTest(defaultForeground = true)
        try {
            // Announce permission while foregrounded.
            coordinator.syncHandsFreeModeState(checkInteractiveItems = true)
            voice.stopSpeaking()
            coordinator.onSpeechDrained()

            // Screen off / app paused -> Bluetooth media button MUST NOT re-open Hands-Free Mode mic!
            coordinator.onAppLifecycleChanged(paused = true)
            coordinator.handleMediaButtonKey(KeyEvent.KEYCODE_HEADSETHOOK, mediaButton)
            ShadowLooper.idleMainLooper()
            assertFalse("Media button must not open SpeechRecognizer while paused/screen-off", state.value.isListening)
            assertFalse("Media button must not open MediaRecorder while paused/screen-off", state.value.isRecordingAudioClip)

            // Tracker must also refuse to bind listeningForPlanGen while backgrounded.
            val tracker = HandsFreeInteractiveStateTracker()
            val announced = tracker.computeInteractiveChange(state.value, state.value.items, state.value.sessionId, isAppInForeground = true) as InteractiveChangeAction.Announce
            tracker.setSpeakingPrompt(announced.planGen, state.value, isAppInForeground = true, speaking = false)
            tracker.onPrepareForListening(state.value, isAppInForeground = false)
            assertEquals(SpokenAnswerLookup.DropStale, tracker.lookupPlanForSpokenAnswer(state.value, state.value.items))

            // Return to foreground -> re-announces permission (DMV2-SEC-05), then after TTS finishes, BT media button uses SpeechRecognizer (not raw audio).
            coordinator.onAppLifecycleChanged(paused = false)
            assertEquals("Resume must re-announce pending permission", 2, earcons.played.count { it == HandsFreeEarcon.NEEDS_INPUT })
            voice.stopSpeaking()
            coordinator.onSpeechDrained()

            coordinator.handleMediaButtonKey(KeyEvent.KEYCODE_HEADSETHOOK, mediaButton)
            ShadowLooper.idleMainLooper()
            assertTrue("BT media button in Hands-Free Mode must use SpeechRecognizer", state.value.isListening)
            assertFalse("BT media button in Hands-Free Mode must never use raw audio capture", state.value.isRecordingAudioClip)

            val shadowRec = shadowOf(ShadowSpeechRecognizer.getLatestSpeechRecognizer())
            shadowRec.triggerOnResults(
                Bundle().apply {
                    putStringArrayList(SpeechRecognizer.RESULTS_RECOGNITION, arrayListOf("allow"))
                },
            )
            assertEquals(listOf(505uL), resolvedPerms)
            assertTrue(sentPrompts.isEmpty())
        } finally {
            mediaButton.release()
            coordinator.release()
            voice.release()
            TurnActionBridge.resetForTest(defaultForeground = false)
        }
    }

    @Test
    fun appLifecyclePauseClearsStaleElicitationAndReannouncesBeforeListeningOnResume() {
        val app = ApplicationProvider.getApplicationContext<Application>()
        shadowOf(app).grantPermissions(Manifest.permission.RECORD_AUDIO)
        registerFakeRecognitionService(app)
        val scope = TestScope(StandardTestDispatcher())
        val earcons = FakeEarconSink()
        val bargeIn = FakeBargeInController()
        val perm = TimelineItem.Permission(
            id = "p-life",
            requestId = 606uL,
            title = "Run rm -rf build",
            options = listOf(PermissionOption("once", "Allow once", "allow_once"), PermissionOption("deny", "Deny", "reject_once")),
        )
        val state = MutableStateFlow(
            RedstartUiState(
                isConnected = true,
                sessionId = "sess-life",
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
            earcons = earcons,
            bargeInMonitor = bargeIn,
        )
        TurnActionBridge.resetForTest(defaultForeground = true)
        try {
            coordinator.syncHandsFreeModeState(checkInteractiveItems = true)
            assertEquals(1, earcons.played.count { it == HandsFreeEarcon.NEEDS_INPUT })
            assertTrue(voice.hasActiveSpeech())

            // App pauses / phone call interrupts before driver hears prompt -> TTS stops & announcement clears.
            coordinator.onAppLifecycleChanged(paused = true)
            assertFalse("Pause must stop active elicitation speech", voice.hasActiveSpeech())

            // App foregrounds -> re-announces permission and does NOT prematurely open mic via resumeHandsFreeModeListeningIfEligible().
            coordinator.onAppLifecycleChanged(paused = false)
            coordinator.resumeHandsFreeModeListeningIfEligible()
            scope.advanceTimeBy(450L)
            scope.runCurrent()
            ShadowLooper.idleMainLooper()
            assertEquals("Resume must re-announce the still-unresolved permission", 2, earcons.played.count { it == HandsFreeEarcon.NEEDS_INPUT })
            assertTrue("Re-announcement speech must be active", voice.hasActiveSpeech())
            assertFalse("Mic must NOT open while re-announcing permission", state.value.isListening)
        } finally {
            coordinator.release()
            voice.release()
            TurnActionBridge.resetForTest(defaultForeground = false)
        }
    }

    @Test
    fun mainThreadAnnounceInteractivePlanKeepsBargeInArmedDuringSpokenElicitation() {
        val app = ApplicationProvider.getApplicationContext<Application>()
        shadowOf(app).grantPermissions(Manifest.permission.RECORD_AUDIO)
        registerFakeRecognitionService(app)
        val scope = TestScope(StandardTestDispatcher())
        val earcons = FakeEarconSink()
        val bargeIn = FakeBargeInController()
        val allowOnce = PermissionOption("once", "Allow once", "allow_once")
        val deny = PermissionOption("deny", "Deny", "reject_once")
        val p1 = TimelineItem.Permission("p-1", 1uL, "Run build", listOf(allowOnce, deny))
        val p2 = TimelineItem.Permission("p-2", 2uL, "Run tests", listOf(allowOnce, deny))
        val state = MutableStateFlow(
            RedstartUiState(
                isConnected = true,
                sessionId = "sess-conc1",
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
                onSendPrompt = { _, _ -> },
                onUpdateDraft = {},
                onCancelActiveTurn = {},
                onResolvePermission = { reqId, _, _ ->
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
            // Announce p-2 on Main thread (where onCancelListening executes synchronously!).
            coordinator.syncHandsFreeModeState(checkInteractiveItems = true)
            assertTrue("Barge-in must arm while p-2 prompt is speaking", bargeIn.isMonitoring)

            // Even after 450ms while TTS is still active, mic must NOT prematurely open!
            scope.advanceTimeBy(450L)
            scope.runCurrent()
            ShadowLooper.idleMainLooper()
            assertFalse("Synchronous onCancelListening must not trigger premature relisten during p-2 speech", state.value.isListening)
            assertTrue("Barge-in must remain armed while p-2 prompt is still speaking", bargeIn.isMonitoring)

            // Finish p-2 speech -> mic opens -> say "allow" -> resolves p-2 and immediately announces stacked p-1 on Main thread!
            voice.stopSpeaking()
            coordinator.onSpeechDrained()
            scope.advanceTimeBy(400L)
            scope.runCurrent()
            ShadowLooper.idleMainLooper()
            assertTrue(state.value.isListening)

            val shadowRec = shadowOf(ShadowSpeechRecognizer.getLatestSpeechRecognizer())
            shadowRec.triggerOnResults(
                Bundle().apply {
                    putStringArrayList(SpeechRecognizer.RESULTS_RECOGNITION, arrayListOf("allow"))
                },
            )
            assertTrue("Barge-in must arm while stacked p-1 prompt is spoken", bargeIn.isMonitoring)

            // Advance 450ms while p-1 TTS is still active -> must NOT prematurely open mic!
            scope.advanceTimeBy(450L)
            scope.runCurrent()
            ShadowLooper.idleMainLooper()
            assertFalse("Must not prematurely open mic while stacked p-1 prompt is speaking", state.value.isListening)
            assertTrue("Barge-in must stay armed during stacked p-1 speech", bargeIn.isMonitoring)
        } finally {
            coordinator.release()
            voice.release()
            TurnActionBridge.resetForTest(defaultForeground = false)
        }
    }

    @Test
    fun bargeInMonitorKeepsActiveUntilMainDispatchAndHonorsCancellation() {
        val app = ApplicationProvider.getApplicationContext<Application>()
        val monitor = HandsFreeBargeInMonitor(app)
        val activeField = HandsFreeBargeInMonitor::class.java.getDeclaredField("active").apply { isAccessible = true }
        val genField = HandsFreeBargeInMonitor::class.java.getDeclaredField("sessionGen").apply { isAccessible = true }
        val activeAtom = activeField.get(monitor) as AtomicBoolean
        val genAtom = genField.get(monitor) as AtomicLong
        val mainLooper = shadowOf(Looper.getMainLooper())
        try {
            // 1. Triggered session keeps isMonitoring = true until Main dispatch runs.
            mainLooper.pause()
            val gen1 = genAtom.incrementAndGet()
            activeAtom.set(true)
            var firedCount = 0
            monitor.dispatchBargeInOnMain(gen1) { firedCount += 1 }
            assertTrue("isMonitoring must stay true while barge-in dispatch is queued on Main", monitor.isMonitoring)
            assertEquals(0, firedCount)

            mainLooper.idle()
            assertFalse("isMonitoring must clear right before invoking onBargeInDetected", monitor.isMonitoring)
            assertEquals("Queued barge-in callback must fire once", 1, firedCount)

            // 2. If stop() runs before Main drains, stale queued dispatch is cancelled.
            mainLooper.pause()
            val gen2 = genAtom.incrementAndGet()
            activeAtom.set(true)
            monitor.dispatchBargeInOnMain(gen2) { firedCount += 1 }
            assertTrue(monitor.isMonitoring)
            monitor.stop()
            assertFalse(monitor.isMonitoring)

            mainLooper.idle()
            assertEquals("Stopped barge-in must not fire stale callback", 1, firedCount)
        } finally {
            monitor.release()
        }
    }

    @Test
    fun voiceControllerStaleQueuedCancelDoesNotDestroyNewerMainStartListening() {
        val app = ApplicationProvider.getApplicationContext<Application>()
        registerFakeRecognitionService(app)
        val voice = VoiceController(app)
        val mainLooper = shadowOf(Looper.getMainLooper())
        try {
            mainLooper.pause()
            val cancelCallbackCount = AtomicInteger(0)
            val queued = CountDownLatch(1)
            val bg = Thread {
                voice.cancelListening { cancelCallbackCount.incrementAndGet() }
                queued.countDown()
            }
            bg.start()
            assertTrue(queued.await(2, TimeUnit.SECONDS))
            bg.join(2_000)

            // Main thread calls startListening synchronously ahead of the queued off-Main cancelListening.
            voice.startListening(onFinalResult = {}, onError = {})
            assertTrue("New Main startListening must be active immediately", voice.state.value.isListening)
            val activeRec = ShadowSpeechRecognizer.getLatestSpeechRecognizer()
            assertNotNull(activeRec)

            // Now drain Main looper so the stale queued cancelListening executes.
            mainLooper.idle()
            assertTrue("Stale queued cancelListening must NOT clear newer startListening", voice.state.value.isListening)
            assertEquals("onCancelled callback must still run so pending counters never leak", 1, cancelCallbackCount.get())
        } finally {
            voice.release()
        }
    }

    @Test
    fun speechPlaybackStartedRearmsBargeInOnsetGrace() {
        val app = ApplicationProvider.getApplicationContext<Application>()
        shadowOf(app).grantPermissions(Manifest.permission.RECORD_AUDIO)
        registerFakeRecognitionService(app)
        val scope = TestScope(StandardTestDispatcher())
        val earcons = FakeEarconSink()
        val bargeIn = FakeBargeInController()
        val state = MutableStateFlow(
            RedstartUiState(
                isConnected = true,
                sessionId = "sess-onset",
                isGenerating = true,
                isSpeaking = true,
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
            earcons = earcons,
            bargeInMonitor = bargeIn,
        )
        TurnActionBridge.resetForTest(defaultForeground = true)
        try {
            coordinator.syncHandsFreeModeState()
            assertTrue(bargeIn.isMonitoring)
            assertEquals(0, bargeIn.rearmCount)
            assertNotNull("VoiceSessionCoordinator must wire onSpeechPlaybackStarted", voice.onSpeechPlaybackStarted)

            // Actual TTS playback onset callback rearms barge-in onset grace while monitoring.
            voice.onSpeechPlaybackStarted?.invoke()
            assertEquals("Actual TTS onset must rearm barge-in grace", 1, bargeIn.rearmCount)
        } finally {
            coordinator.release()
            voice.release()
            TurnActionBridge.resetForTest(defaultForeground = false)
        }
    }

    @Test
    fun startPushToTalkHandoffPreventsBargeInRestartAndGeneratingTransitionsSyncBargeIn() {
        val app = ApplicationProvider.getApplicationContext<Application>()
        shadowOf(app).grantPermissions(Manifest.permission.RECORD_AUDIO)
        registerFakeRecognitionService(app)
        val scope = TestScope(StandardTestDispatcher())
        val earcons = FakeEarconSink()
        val bargeIn = FakeBargeInController()
        val state = MutableStateFlow(
            RedstartUiState(
                isConnected = true,
                sessionId = "sess-gen-sync",
                isGenerating = false,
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
                onCancelActiveTurn = {},
            ),
            earcons = earcons,
            bargeInMonitor = bargeIn,
        )
        TurnActionBridge.resetForTest(defaultForeground = true)
        try {
            // Simulate prepareOptimisticPromptTurn order: onTurnStarted() -> isGenerating = true -> syncHandsFreeModeState().
            coordinator.onTurnStarted()
            assertFalse("Barge-in does not arm before isGenerating flips true", bargeIn.isMonitoring)
            state.update { it.copy(isGenerating = true) }
            coordinator.syncHandsFreeModeState()
            assertTrue("Barge-in must arm during Thinking once isGenerating flips true and syncs", bargeIn.isMonitoring)

            // Simulate cancelActiveTurn order: isGenerating = false -> syncHandsFreeModeState().
            state.update { it.copy(isGenerating = false) }
            coordinator.syncHandsFreeModeState()
            assertFalse("Barge-in must disarm immediately when cancelActiveTurn clears isGenerating", bargeIn.isMonitoring)

            // Simulate remote turn start (mutateTimeline order): isGenerating = true BEFORE onIncomingTurnActivity(wasGenerating = false).
            state.update { it.copy(isGenerating = true) }
            coordinator.onIncomingTurnActivity(wasGenerating = false)
            assertTrue("Barge-in must arm on incoming remote turn activity after isGenerating flips true", bargeIn.isMonitoring)
        } finally {
            coordinator.release()
            voice.release()
            TurnActionBridge.resetForTest(defaultForeground = false)
        }
    }
}
