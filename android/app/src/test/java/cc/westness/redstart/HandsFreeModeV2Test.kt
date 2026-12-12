package cc.westness.redstart

import android.Manifest
import android.app.Application
import android.content.ComponentName
import android.content.IntentFilter
import android.os.Bundle
import android.speech.RecognitionService
import android.speech.SpeechRecognizer
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.test.SemanticsMatcher
import androidx.compose.ui.test.junit4.createComposeRule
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
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.shadows.ShadowLooper
import org.robolectric.shadows.ShadowSpeechRecognizer
import java.util.concurrent.TimeUnit
import uniffi.redstart_core.ElicitationFieldInfo
import uniffi.redstart_core.ElicitationOptionInfo
import uniffi.redstart_core.PermissionOption
import uniffi.redstart_core.UserQuestionInfo
import uniffi.redstart_core.UserQuestionOptionInfo

@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
class HandsFreeModeV2Test {
    @get:Rule
    @Suppress("DEPRECATION")
    val composeRule = createComposeRule()

    private class FakeEarconSink : HandsFreeEarconSink {
        val played = mutableListOf<HandsFreeEarcon>()
        var released = false
        override fun play(earcon: HandsFreeEarcon) {
            played += earcon
        }
        override fun release() {
            released = true
        }
    }

    private class FakeBargeInController : HandsFreeBargeInController {
        override var isMonitoring: Boolean = false
        var startCount = 0
        var stopCount = 0
        var released = false
        private var onDetected: (() -> Unit)? = null

        override fun start(onBargeInDetected: () -> Unit) {
            isMonitoring = true
            startCount += 1
            onDetected = onBargeInDetected
        }

        override fun stop() {
            if (isMonitoring) stopCount += 1
            isMonitoring = false
            onDetected = null
        }

        override fun release() {
            stop()
            released = true
        }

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
    fun earconCatalogMapsEveryCueToBundledOggAssetWithBoundedGainAndGrace() {
        val app = ApplicationProvider.getApplicationContext<Application>()
        val seenResIds = mutableSetOf<Int>()
        for (earcon in HandsFreeEarcon.entries) {
            val spec = HandsFreeEarconCatalog.specFor(earcon)
            assertTrue("Expected unique raw resource for $earcon", seenResIds.add(spec.rawResId))
            assertTrue("Expected audible bounded volume for $earcon, got ${spec.volume}", spec.volume in 0.3f..1.0f)
            assertTrue("Expected barge-in grace >= 500ms for $earcon", spec.bargeInGraceMs >= 500L)
            val bytes = app.resources.openRawResource(spec.rawResId).use { it.readBytes() }
            assertTrue("Expected non-empty Ogg asset for $earcon", bytes.size > 2_000)
            assertEquals("Expected OggS header for $earcon", "OggS", String(bytes, 0, 4, Charsets.US_ASCII))
        }
    }

    @Test
    fun bargeInDetectorSuppressesGraceAndNoiseSpikesAndTriggersOnSustainedSpeech() {
        val detector = HandsFreeBargeInDetector(BargeInConfig.HARDWARE_AEC)
        detector.reset(nowMs = 1_000L)

        // Loud TTS onset during 800ms grace window must never trigger.
        for (t in 1_000L..1_780L step 20L) {
            assertFalse("Grace window must suppress barge-in at $t", detector.onRmsFrame(0.60f, t))
        }

        // Steady moderate cabin/road noise adapts floor without triggering.
        for (t in 1_820L..2_420L step 20L) {
            assertFalse(detector.onRmsFrame(0.06f, t))
        }

        // Short transient bump / cough (300ms < 520ms sustainedSpeechMs) must NOT trigger.
        for (t in 2_440L..2_720L step 20L) {
            assertFalse(detector.onRmsFrame(0.45f, t))
        }
        assertFalse(detector.onRmsFrame(0.02f, 2_740L))
        assertFalse(detector.onRmsFrame(0.02f, 2_820L))

        // Invalid NaN/Inf/negative inputs are ignored safely.
        assertFalse(detector.onRmsFrame(Float.NaN, 2_840L))
        assertFalse(detector.onRmsFrame(Float.POSITIVE_INFINITY, 2_860L))
        assertFalse(detector.onRmsFrame(-0.5f, 2_880L))

        // Sustained human speech (>= 520ms active frames) with one brief 40ms consonant dip triggers cleanly once.
        var firedAt = -1L
        val speechFrames = buildList {
            for (step in 0 until 32) {
                val t = 3_000L + step * 20L
                val rms = if (step == 6 || step == 7) 0.04f else 0.55f // 40ms consonant dip within 60ms tolerance
                add(t to rms)
            }
        }
        for ((t, rms) in speechFrames) {
            if (detector.onRmsFrame(rms, t)) {
                firedAt = t
                break
            }
        }
        // 26 active 20ms frames (520ms) + 2 dipped frames (steps 6 & 7) -> fires on step 27 (3000 + 27*20 = 3540ms).
        assertEquals(3_540L, firedAt)

        // Detector must not fire a second time until explicitly reset.
        assertFalse(detector.onRmsFrame(0.60f, 3_560L))

        // RMS calculation helper bounds and accuracy check.
        assertEquals(0f, HandsFreeBargeInDetector.computeNormalizedRms(ShortArray(0), 0), 0.0001f)
        val halfScale = ShortArray(320) { (Short.MAX_VALUE / 2).toShort() }
        assertEquals(0.5f, HandsFreeBargeInDetector.computeNormalizedRms(halfScale, halfScale.size), 0.01f)
    }

    @Test
    fun voiceElicitationClassifierAndParserEnforceSafetyAndAccuracy() {
        val allowOnce = PermissionOption("opt-once", "Allow once", "allow_once")
        val allowAlways = PermissionOption("opt-always", "Allow always", "allow_always")
        val deny = PermissionOption("opt-deny", "Deny", "reject_once")
        val perm = TimelineItem.Permission(
            id = "p-1",
            requestId = 42uL,
            title = "Run `cargo test`",
            options = listOf(allowOnce, allowAlways, deny),
        )
        val permPlan = HandsFreeVoiceElicitation.classify(perm) as HandsFreeInteractivePlan.PermissionApproval
        val spoken = HandsFreeVoiceElicitation.formatSpokenPrompt(permPlan)
        assertTrue(spoken.contains("Run cargo test"))
        assertTrue(spoken.contains("allow, allow always, or deny"))

        // Ambiguous "yes" / "allow" strictly maps to allow_once (never escalates to allow_always).
        val yesAns = HandsFreeVoiceElicitation.parseVoiceAnswer(permPlan, "Yes, go ahead") as HandsFreeVoiceAnswer.ResolvePermission
        assertEquals(allowOnce, yesAns.option)
        val allowAns = HandsFreeVoiceElicitation.parseVoiceAnswer(permPlan, "allow") as HandsFreeVoiceAnswer.ResolvePermission
        assertEquals(allowOnce, allowAns.option)

        // Explicit "allow always" maps to allow_always.
        val alwaysAns = HandsFreeVoiceElicitation.parseVoiceAnswer(permPlan, "allow always") as HandsFreeVoiceAnswer.ResolvePermission
        assertEquals(allowAlways, alwaysAns.option)

        // Negated allow MUST map to deny, never allow!
        val dontAllowAns = HandsFreeVoiceElicitation.parseVoiceAnswer(permPlan, "don't allow") as HandsFreeVoiceAnswer.ResolvePermission
        assertEquals(deny, dontAllowAns.option)
        val noAns = HandsFreeVoiceElicitation.parseVoiceAnswer(permPlan, "No, deny it") as HandsFreeVoiceAnswer.ResolvePermission
        assertEquals(deny, noAns.option)
        assertEquals(HandsFreeVoiceAnswer.RepeatPrompt, HandsFreeVoiceElicitation.parseVoiceAnswer(permPlan, "repeat"))

        // Single-choice enum elicitation supports numbers, ordinals, label match, and cancel.
        val enumItem = TimelineItem.Elicitation(
            id = "el-1",
            requestIdJson = "7",
            mode = "form",
            message = "Pick deploy environment",
            fields = listOf(
                ElicitationFieldInfo(
                    name = "env",
                    title = "Environment",
                    description = null,
                    fieldType = "enum",
                    required = true,
                    options = listOf(
                        ElicitationOptionInfo("staging", "Staging (recommended)", null),
                        ElicitationOptionInfo("prod", "Production", null),
                    ),
                    defaultValue = null,
                ),
            ),
        )
        val enumPlan = HandsFreeVoiceElicitation.classify(enumItem) as HandsFreeInteractivePlan.SingleChoiceQuestion
        val pick2 = HandsFreeVoiceElicitation.parseVoiceAnswer(enumPlan, "option two") as HandsFreeVoiceAnswer.ResolveElicitation
        assertEquals("accept", pick2.action)
        assertTrue(pick2.contentJson?.contains("\"prod\"") == true)
        val pickRec = HandsFreeVoiceElicitation.parseVoiceAnswer(enumPlan, "recommended") as HandsFreeVoiceAnswer.ResolveElicitation
        assertTrue(pickRec.contentJson?.contains("\"staging\"") == true)
        val pickCancel = HandsFreeVoiceElicitation.parseVoiceAnswer(enumPlan, "cancel") as HandsFreeVoiceAnswer.ResolveElicitation
        assertEquals("cancel", pickCancel.action)

        // Screen-only safety classification: URL, sensitive password/API key, multi-field, multiSelect, >5 options.
        val urlItem = TimelineItem.Elicitation(id = "el-url", requestIdJson = "8", mode = "url", message = "Sign in", url = "https://example.com")
        assertTrue(HandsFreeVoiceElicitation.classify(urlItem) is HandsFreeInteractivePlan.ScreenOnly)

        val secretItem = TimelineItem.Elicitation(
            id = "el-sec",
            requestIdJson = "9",
            mode = "form",
            message = "Enter credentials",
            fields = listOf(ElicitationFieldInfo("api_key", "API Key", null, "enum", true, listOf(ElicitationOptionInfo("a", "A", null)), null)),
        )
        assertTrue(HandsFreeVoiceElicitation.classify(secretItem) is HandsFreeInteractivePlan.ScreenOnly)

        val multiField = TimelineItem.Elicitation(
            id = "el-multi",
            requestIdJson = "10",
            mode = "form",
            message = "Configure build",
            fields = listOf(
                ElicitationFieldInfo("a", "A", null, "boolean", true, emptyList(), null),
                ElicitationFieldInfo("b", "B", null, "boolean", true, emptyList(), null),
            ),
        )
        assertTrue(HandsFreeVoiceElicitation.classify(multiField) is HandsFreeInteractivePlan.ScreenOnly)

        val multiSelectPerm = TimelineItem.Permission(
            id = "p-ms",
            requestId = 43uL,
            title = "Select features",
            options = listOf(allowOnce),
            questions = listOf(
                UserQuestionInfo(
                    question = "Which features?",
                    header = null,
                    options = listOf(UserQuestionOptionInfo("A", null), UserQuestionOptionInfo("B", null)),
                    multiSelect = true,
                ),
            ),
        )
        assertTrue(HandsFreeVoiceElicitation.classify(multiSelectPerm) is HandsFreeInteractivePlan.ScreenOnly)
    }

    @Test
    fun bargeInStopsTtsCancelsActiveTurnPlaysEarconAndStartsListening() {
        val app = ApplicationProvider.getApplicationContext<Application>()
        shadowOf(app).grantPermissions(Manifest.permission.RECORD_AUDIO)
        registerFakeRecognitionService(app)
        val dispatcher = StandardTestDispatcher()
        val scope = TestScope(dispatcher)
        val earcons = FakeEarconSink()
        val bargeIn = FakeBargeInController()
        var turnCancelled = 0
        val sentPrompts = mutableListOf<String>()
        val state = MutableStateFlow(
            RedstartUiState(
                isConnected = true,
                sessionId = "sess-1",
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
                onSendPrompt = { text, _ -> sentPrompts += text },
                onUpdateDraft = {},
                onCancelActiveTurn = { turnCancelled += 1 },
            ),
            earcons = earcons,
            bargeInMonitor = bargeIn,
        )
        TurnActionBridge.resetForTest(defaultForeground = true)
        try {
            // Voice state reports speaking -> barge-in monitor must arm automatically.
            coordinator.syncHandsFreeModeState()
            assertTrue("Barge-in monitor must arm while Hands-Free Mode is speaking", bargeIn.isMonitoring)

            // Driver starts talking over TTS -> stops TTS, cancels turn, plays INTERRUPTED, opens SpeechRecognizer.
            bargeIn.simulateSpeechBargeIn()
            ShadowLooper.idleMainLooper()

            assertFalse("Barge-in monitor must be stopped before SpeechRecognizer starts", bargeIn.isMonitoring)
            assertFalse("TTS must stop on barge-in", state.value.isSpeaking)
            assertEquals("Active streaming turn must be cancelled on barge-in", 1, turnCancelled)
            assertTrue("SpeechRecognizer must open immediately on barge-in", state.value.isListening)
            assertTrue("INTERRUPTED earcon must play on barge-in", HandsFreeEarcon.INTERRUPTED in earcons.played)

            // Deliver the driver's interrupting prompt -> holds pause grace so pauses don't cut off, then dispatches cleanly.
            val shadowRec = shadowOf(ShadowSpeechRecognizer.getLatestSpeechRecognizer())
            shadowRec.triggerOnResults(
                Bundle().apply {
                    putStringArrayList(SpeechRecognizer.RESULTS_RECOGNITION, arrayListOf("actually check the git log"))
                },
            )
            assertTrue("Should hold utterance during Hands-Free Mode pause grace", sentPrompts.isEmpty())
            assertTrue("Mic should stay open during Hands-Free Mode pause grace", state.value.isListening)
            ShadowLooper.idleMainLooper(HANDS_FREE_UTTERANCE_PAUSE_GRACE_MS + 100L, TimeUnit.MILLISECONDS)
            assertEquals(listOf("actually check the git log"), sentPrompts)
            assertTrue("SENT earcon must play when voice prompt dispatches", HandsFreeEarcon.SENT in earcons.played)
        } finally {
            coordinator.release()
            voice.release()
            TurnActionBridge.resetForTest(defaultForeground = false)
        }
    }

    @Test
    fun spokenPermissionResolvesHandsFreeAndScreenOnlyElicitationPausesSafely() {
        val app = ApplicationProvider.getApplicationContext<Application>()
        shadowOf(app).grantPermissions(Manifest.permission.RECORD_AUDIO)
        registerFakeRecognitionService(app)
        val dispatcher = StandardTestDispatcher()
        val scope = TestScope(dispatcher)
        val earcons = FakeEarconSink()
        val bargeIn = FakeBargeInController()
        val resolvedPerms = mutableListOf<Pair<ULong, PermissionOption?>>()
        val sentPrompts = mutableListOf<String>()
        val allowOnce = PermissionOption("allow-1", "Allow once", "allow_once")
        val deny = PermissionOption("deny-1", "Deny", "reject_once")
        val permItem = TimelineItem.Permission(
            id = "p-99",
            requestId = 99uL,
            title = "Edit Cargo.toml",
            options = listOf(allowOnce, deny),
        )
        val state = MutableStateFlow(
            RedstartUiState(
                isConnected = true,
                sessionId = "sess-voice-el",
                isGenerating = true,
                voiceRepliesEnabled = true,
                handsFreeEnabled = true,
                pttAutoSendEnabled = true,
                isHandsFreeMode = true,
                items = listOf(permItem),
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
                onResolvePermission = { reqId, opt, _ ->
                    resolvedPerms += reqId to opt
                    state.update { cur ->
                        cur.copy(items = cur.items.map { if (it is TimelineItem.Permission) it.copy(resolvedLabel = "Allowed") else it })
                    }
                },
            ),
            earcons = earcons,
            bargeInMonitor = bargeIn,
        )
        TurnActionBridge.resetForTest(defaultForeground = true)
        try {
            // 1. Permission arrives in Hands-Free Mode -> plays NEEDS_INPUT and speaks prompt via TTS.
            coordinator.syncHandsFreeModeState(checkInteractiveItems = true)
            assertTrue(HandsFreeEarcon.NEEDS_INPUT in earcons.played)
            assertTrue("Expected spoken permission prompt in TTS", voice.hasActiveSpeech())

            // 2. TTS finishes speaking -> automatically listens for the driver's spoken decision.
            voice.stopSpeaking()
            coordinator.onSpeechDrained()
            scope.advanceTimeBy(400L)
            scope.runCurrent()
            ShadowLooper.idleMainLooper()
            assertTrue("Must auto-listen for spoken permission answer", state.value.isListening)

            // 3. Driver says "allow" -> resolves permission directly, plays CONFIRMED, does NOT send chat prompt!
            val shadowRec = shadowOf(ShadowSpeechRecognizer.getLatestSpeechRecognizer())
            assertNotNull(shadowRec)
            shadowRec.triggerOnResults(
                Bundle().apply {
                    putStringArrayList(SpeechRecognizer.RESULTS_RECOGNITION, arrayListOf("allow"))
                },
            )
            assertEquals(listOf(99uL to allowOnce), resolvedPerms)
            assertTrue("Spoken permission answer must NOT be sent as a chat message", sentPrompts.isEmpty())
            assertTrue(HandsFreeEarcon.CONFIRMED in earcons.played)

            // 4. Screen-only URL elicitation arrives -> plays SCREEN_ONLY, announces pull-over, does NOT auto-listen.
            val urlEl = TimelineItem.Elicitation(
                id = "el-oauth",
                requestIdJson = "\"req-1\"",
                mode = "url",
                message = "Complete OAuth sign-in",
                url = "https://auth.example.com",
            )
            state.update { it.copy(items = it.items + urlEl, isListening = false) }
            coordinator.syncHandsFreeModeState(checkInteractiveItems = true)
            assertTrue(HandsFreeEarcon.SCREEN_ONLY in earcons.played)

            voice.stopSpeaking()
            coordinator.onSpeechDrained()
            scope.advanceTimeBy(400L)
            scope.runCurrent()
            ShadowLooper.idleMainLooper()
            assertFalse("Screen-only elicitation must NOT auto-listen", state.value.isListening)
            assertFalse("Screen-only elicitation must NOT arm barge-in", bargeIn.isMonitoring)
        } finally {
            coordinator.release()
            voice.release()
            TurnActionBridge.resetForTest(defaultForeground = false)
        }
    }

    @Test
    fun handsFreeModeOverlayShowsOnlyGlanceableOneToTwoWordStateLabelForEveryPhase() {
        val expected = mapOf(
            HandsFreePhase.LISTENING to "Listening",
            HandsFreePhase.THINKING to "Thinking…",
            HandsFreePhase.SPEAKING to "Speaking",
            HandsFreePhase.NEEDS_INPUT to "Needs input",
            HandsFreePhase.PAUSED to "Paused",
            HandsFreePhase.READY to "Ready",
            HandsFreePhase.DISCONNECTED to "Offline",
        )
        for ((phase, label) in expected) {
            assertTrue("Label '$label' must be 1-2 words", label.split(' ').size in 1..2)
            assertEquals(label, handsFreePhaseLabel(phase))
        }

        composeRule.mainClock.autoAdvance = false
        composeRule.setContent {
            RedstartTheme {
                HandsFreeModeOverlay(
                    phase = HandsFreePhase.NEEDS_INPUT,
                    voiceRmsDb = 4f,
                    isPaused = false,
                    onCanvasTap = {},
                    onPrimaryTap = {},
                    onTogglePause = {},
                    onExit = {},
                )
            }
        }
        composeRule.mainClock.advanceTimeBy(64L)

        val visibleTexts = composeRule.onAllNodes(SemanticsMatcher.keyIsDefined(SemanticsProperties.Text))
            .fetchSemanticsNodes()
            .flatMap { it.config[SemanticsProperties.Text] }
            .map { it.text }
        assertEquals(listOf("Needs input"), visibleTexts)
    }
}
