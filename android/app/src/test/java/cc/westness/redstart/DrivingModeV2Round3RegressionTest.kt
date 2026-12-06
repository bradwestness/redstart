package cc.westness.redstart

import android.Manifest
import android.app.Application
import android.content.ComponentName
import android.content.IntentFilter
import android.os.Looper
import android.speech.RecognitionService
import androidx.lifecycle.viewModelScope
import androidx.test.core.app.ApplicationProvider
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.Job
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.test.StandardTestDispatcher
import kotlinx.coroutines.test.TestScope
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.shadows.ShadowLooper
import uniffi.redstart_core.ElicitationFieldInfo
import uniffi.redstart_core.ElicitationOptionInfo
import uniffi.redstart_core.PermissionOption
import uniffi.redstart_core.UserQuestionInfo
import uniffi.redstart_core.UserQuestionOptionInfo
import java.util.Collections
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicInteger
import java.util.concurrent.atomic.AtomicLong

@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
class DrivingModeV2Round3RegressionTest {
    private class FakeEarconSink : DrivingEarconSink {
        val played: MutableList<DrivingEarcon> = Collections.synchronizedList(mutableListOf())
        override fun play(earcon: DrivingEarcon) {
            played += earcon
        }
        override fun release() = Unit
    }

    private open class FakeBargeInController : DrivingBargeInController {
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
    fun findDenyOptionNeverSelectsAllowAlwaysOrDontAskAgainOrNoSandbox() {
        // Case A: allow-only list where allow_always has "don't ask again" wording.
        val allowOnce = PermissionOption("allow_once", "Yes", "allow_once")
        val allowAlwaysDontAsk = PermissionOption("allow_always", "Yes, and don't ask again", "allow_always")
        assertNull(
            "findDenyOption must NEVER select allow_always with 'don't ask again'",
            DrivingVoiceSafety.findDenyOption(listOf(allowOnce, allowAlwaysDontAsk)),
        )
        val planA = DrivingVoiceElicitation.classify(
            TimelineItem.Permission("p-a", 11uL, "Run rm -rf /workspace", listOf(allowOnce, allowAlwaysDontAsk)),
        ) as DrivingInteractivePlan.PermissionApproval
        assertNull(planA.denyOption)
        val denyAns = DrivingVoiceElicitation.parseVoiceAnswer(planA, "deny") as DrivingVoiceAnswer.ResolvePermission
        assertNull("Spoken 'deny' must cancel (option=null), never send allow_always", denyAns.option)
        val noAns = DrivingVoiceElicitation.parseVoiceAnswer(planA, "no") as DrivingVoiceAnswer.ResolvePermission
        assertNull("Spoken 'no' must cancel (option=null), never send allow_always", noAns.option)

        // Case B: persistent allow ("Yes, don't ask again") ordered BEFORE kind="cancel" (or kind=null Cancel).
        val dontAskAllow = PermissionOption("dont_ask", "Yes, don't ask again", "allow")
        val cancelKind = PermissionOption("cancel", "Cancel", "cancel")
        assertEquals(
            cancelKind,
            DrivingVoiceSafety.findDenyOption(listOf(allowOnce, dontAskAllow, cancelKind)),
        )
        val cancelNullKind = PermissionOption("cancel_opt", "Cancel", null)
        assertEquals(
            cancelNullKind,
            DrivingVoiceSafety.findDenyOption(listOf(allowOnce, dontAskAllow, cancelNullKind)),
        )

        // Case C: "Allow (no sandbox)" and bare "Don't ask again" must NEVER be treated as denyOption.
        val allowNoSandbox = PermissionOption("allow_once", "Allow (no sandbox)", "allow_once")
        val allowNoSandboxNullKind = PermissionOption("opt_2", "Allow (no sandbox)", null)
        val bareDontAsk = PermissionOption("dont_ask", "Don't ask again", null)
        assertNull(DrivingVoiceSafety.findDenyOption(listOf(allowNoSandbox)))
        assertNull(DrivingVoiceSafety.findDenyOption(listOf(allowNoSandboxNullKind)))
        assertNull(DrivingVoiceSafety.findDenyOption(listOf(bareDontAsk)))

        // Case D: explicit reject_always kind with "don't ask again" wording is still recognized as deny.
        val rejectAlways = PermissionOption("reject_always", "No, don't ask again", "reject_always")
        assertEquals(rejectAlways, DrivingVoiceSafety.findDenyOption(listOf(allowOnce, rejectAlways)))

        // Case E: PermissionQuestion with dontAskAllow and no explicit cancel option cancels with option=null.
        val qItem = TimelineItem.Permission(
            id = "p-q",
            requestId = 12uL,
            title = "Choose action",
            options = listOf(allowOnce, dontAskAllow),
            questions = listOf(
                UserQuestionInfo("Target?", null, listOf(UserQuestionOptionInfo("Dev", null)), multiSelect = false),
            ),
        )
        val qPlan = DrivingVoiceElicitation.classify(qItem) as DrivingInteractivePlan.SingleChoiceQuestion
        val cancelChoice = DrivingVoiceElicitation.parseVoiceAnswer(qPlan, "cancel") as DrivingVoiceAnswer.ResolvePermission
        assertNull("PermissionQuestion cancel must send option=null, never dont_ask", cancelChoice.option)
    }

    @Test
    fun booleanElicitationCancelsOnMultiWordCancelAndRejectsHesitantNegatives() {
        val boolPlan = DrivingVoiceElicitation.classify(
            TimelineItem.Elicitation(
                id = "el-bool",
                requestIdJson = "701",
                mode = "form",
                message = "Run in dry-run mode?",
                fields = listOf(
                    ElicitationFieldInfo("dry_run", "Dry run", null, "boolean", true, emptyList(), null),
                ),
            ),
        ) as DrivingInteractivePlan.SingleChoiceQuestion

        val cancelPhrases = listOf(
            "cancel that",
            "cancel please",
            "please cancel",
            "cancel it",
            "decline that",
            "abort that",
            "skip it",
            "no, cancel",
            "never mind that",
        )
        for (phrase in cancelPhrases) {
            val ans = DrivingVoiceElicitation.parseVoiceAnswer(boolPlan, phrase) as DrivingVoiceAnswer.ResolveElicitation
            assertEquals("Expected cancel action for '$phrase'", "cancel", ans.action)
            assertNull("Cancel must not submit contentJson for '$phrase'", ans.contentJson)
        }

        val hesitantPhrases = listOf("no, wait", "no hold on", "no what did it say", "not sure", "don't know")
        for (phrase in hesitantPhrases) {
            assertEquals(
                "Hesitant phrase '$phrase' must return Unrecognized, never accept=false",
                DrivingVoiceAnswer.Unrecognized,
                DrivingVoiceElicitation.parseVoiceAnswer(boolPlan, phrase),
            )
        }

        for (falsePhrase in listOf("no", "false", "nope", "nah", "negative", "no thanks", "do not")) {
            val ans = DrivingVoiceElicitation.parseVoiceAnswer(boolPlan, falsePhrase) as DrivingVoiceAnswer.ResolveElicitation
            assertEquals("accept", ans.action)
            assertEquals("{\"dry_run\":false}", ans.contentJson)
        }

        for (truePhrase in listOf("yes", "true", "yes please")) {
            val ans = DrivingVoiceElicitation.parseVoiceAnswer(boolPlan, truePhrase) as DrivingVoiceAnswer.ResolveElicitation
            assertEquals("accept", ans.action)
            assertEquals("{\"dry_run\":true}", ans.contentJson)
        }

        // Enum option whose label starts with "Skip" must still select the option when spoken verbatim.
        val enumPlan = DrivingVoiceElicitation.classify(
            TimelineItem.Elicitation(
                id = "el-enum",
                requestIdJson = "702",
                mode = "form",
                message = "Test mode?",
                fields = listOf(
                    ElicitationFieldInfo(
                        name = "mode",
                        title = "Mode",
                        description = null,
                        fieldType = "enum",
                        required = true,
                        options = listOf(
                            ElicitationOptionInfo("run_all", "Run all", null),
                            ElicitationOptionInfo("skip_tests", "Skip tests", null),
                        ),
                        defaultValue = null,
                    ),
                ),
            ),
        ) as DrivingInteractivePlan.SingleChoiceQuestion
        val picked = DrivingVoiceElicitation.parseVoiceAnswer(enumPlan, "skip tests") as DrivingVoiceAnswer.ResolveElicitation
        assertEquals("accept", picked.action)
        assertEquals("{\"mode\":\"skip_tests\"}", picked.contentJson)
        val cancelled = DrivingVoiceElicitation.parseVoiceAnswer(enumPlan, "skip it") as DrivingVoiceAnswer.ResolveElicitation
        assertEquals("cancel", cancelled.action)
    }

    @Test
    fun drivingModeMicEntryPointsAndScreenOnlyRespectAppPausedForegroundGuard() {
        val app = ApplicationProvider.getApplicationContext<Application>()
        shadowOf(app).grantPermissions(Manifest.permission.RECORD_AUDIO)
        registerFakeRecognitionService(app)
        val scope = TestScope(StandardTestDispatcher())
        val earcons = FakeEarconSink()
        val bargeIn = FakeBargeInController()
        val state = MutableStateFlow(
            RedstartUiState(
                isConnected = true,
                sessionId = "sess-fg",
                voiceRepliesEnabled = true,
                handsFreeEnabled = true,
                pttAutoSendEnabled = true,
                isDrivingMode = true,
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
            coordinator.onAppLifecycleChanged(paused = true)

            // Quick-voice / direct startPushToTalk and canvas tap must NOT open mic or play earcons while paused.
            coordinator.startPushToTalk(allowRawAudio = false)
            coordinator.onDrivingModeTap(allowCancelTurn = true)
            ShadowLooper.idleMainLooper()
            assertFalse("startPushToTalk must not open mic while app is paused", state.value.isListening)
            assertTrue("No earcons may play while app is paused", earcons.played.isEmpty())

            // ScreenOnly item while paused must suppress SCREEN_ONLY earcon and TTS playback too.
            val secretItem = TimelineItem.Elicitation(
                id = "el-secret-paused",
                requestIdJson = "801",
                mode = "form",
                message = "Enter API token",
                fields = listOf(ElicitationFieldInfo("api_token", "API Token", null, "string", true, emptyList(), null)),
            )
            state.update { it.copy(items = listOf(secretItem)) }
            coordinator.startPushToTalk(allowRawAudio = false)
            coordinator.onDrivingModeTap(allowCancelTurn = true)
            assertFalse(state.value.isListening)
            assertTrue("ScreenOnly earcon must be suppressed while paused", earcons.played.isEmpty())
            assertFalse("ScreenOnly TTS must be suppressed while paused", voice.hasActiveSpeech())

            // Direct engine.blockIfScreenOnly still blocks (returns true) while suppressing audio when backgrounded.
            val engineSpoken = mutableListOf<String>()
            val engineEarcons = FakeEarconSink()
            val engine = DrivingModeV2Engine(
                state = state,
                earcons = engineEarcons,
                bargeIn = FakeBargeInController(),
                callbacks = DrivingModeV2Callbacks(
                    isAppInForeground = { false },
                    hasRecordAudioPermission = { true },
                    hasActiveSpeech = { false },
                    onStartListening = {},
                    onCancelListening = {},
                    onStopSpeaking = {},
                    onSpeakElicitation = { engineSpoken += it },
                    onCancelTurn = {},
                    onResolvePermission = { _, _, _ -> },
                    onResolveElicitation = { _, _, _ -> },
                    onScheduleRelistenForElicitation = {},
                ),
            )
            assertTrue("blockIfScreenOnly must still block transcript/mic while paused", engine.blockIfScreenOnly(state.value.items))
            assertTrue("blockIfScreenOnly must not play earcons while paused", engineEarcons.played.isEmpty())
            assertTrue("blockIfScreenOnly must not speak TTS while paused", engineSpoken.isEmpty())
        } finally {
            coordinator.release()
            voice.release()
            TurnActionBridge.resetForTest(defaultForeground = false)
        }
    }

    @Test
    fun concurrentInteractiveAnnouncementsSerializeAndAbortStalePrompts() {
        val allowOnce = PermissionOption("once", "Allow once", "allow_once")
        val deny = PermissionOption("deny", "Deny", "reject_once")
        val perm1 = TimelineItem.Permission("p-1", 1uL, "Read harmless status", listOf(allowOnce, deny))
        val perm2 = TimelineItem.Permission("p-2", 2uL, "Run destructive cleanup", listOf(allowOnce, deny))

        val state = MutableStateFlow(
            RedstartUiState(
                isConnected = true,
                sessionId = "sess-conc",
                isGenerating = true,
                isDrivingMode = true,
                items = listOf(perm1),
            ),
        )
        val thread1InStop = CountDownLatch(1)
        val releaseThread1Stop = CountDownLatch(1)
        val stopCalls = AtomicInteger(0)
        val bargeIn = object : FakeBargeInController() {
            override fun stop() {
                super.stop()
                if (stopCalls.incrementAndGet() == 1) {
                    thread1InStop.countDown()
                    releaseThread1Stop.await(3, TimeUnit.SECONDS)
                }
            }
        }
        val spoken = Collections.synchronizedList(mutableListOf<String>())
        val stopSpeechCount = AtomicInteger(0)
        val earcons = FakeEarconSink()
        val foreground = AtomicBoolean(true)
        val engine = DrivingModeV2Engine(
            state = state,
            earcons = earcons,
            bargeIn = bargeIn,
            callbacks = DrivingModeV2Callbacks(
                isAppInForeground = { foreground.get() },
                hasRecordAudioPermission = { true },
                hasActiveSpeech = { spoken.isNotEmpty() },
                onStartListening = {},
                onCancelListening = {},
                onStopSpeaking = { stopSpeechCount.incrementAndGet() },
                onStopElicitationSpeech = { stopSpeechCount.incrementAndGet() },
                onSpeakElicitation = { spoken += it },
                onCancelTurn = {},
                onResolvePermission = { _, _, _ -> },
                onResolveElicitation = { _, _, _ -> },
                onScheduleRelistenForElicitation = {},
            ),
        )

        // Thread 1 announces perm1 and stalls inside stopBargeInLocked().
        val t1 = Thread { engine.onInteractiveItemsChanged(state.value.items, state.value.sessionId) }
        t1.start()
        assertTrue("Thread 1 should reach stopBargeInLocked", thread1InStop.await(2, TimeUnit.SECONDS))

        // While Thread 1 is stalled holding announceLock, perm2 arrives on Thread 2.
        state.update { it.copy(items = listOf(perm1, perm2)) }
        val t2 = Thread { engine.onInteractiveItemsChanged(state.value.items, state.value.sessionId) }
        t2.start()

        // Release Thread 1 once Thread 2 has installed perm2 (poll until tracker's activePlanGen advances).
        val deadline = System.nanoTime() + TimeUnit.SECONDS.toNanos(2)
        val trackerField = DrivingModeV2Engine::class.java.getDeclaredField("tracker").apply { isAccessible = true }
        val tracker = trackerField.get(engine) as DrivingInteractiveStateTracker
        while (!tracker.hasAnnouncedActivePlanForLatest(state.value.items, state.value.sessionId) &&
            System.nanoTime() < deadline
        ) {
            Thread.yield()
        }
        assertTrue(tracker.hasAnnouncedActivePlanForLatest(state.value.items, state.value.sessionId))
        releaseThread1Stop.countDown()
        t1.join(3_000)
        t2.join(3_000)

        assertEquals("Only perm2 may be spoken; stale perm1 must abort before TTS", 1, spoken.size)
        assertTrue("Expected perm2 prompt, got: ${spoken.firstOrNull()}", spoken[0].contains("Run destructive cleanup"))

        // Sub-case 2: if exit/pause happens concurrently DURING onSpeakElicitation, stale prompt is immediately silenced.
        val state2 = MutableStateFlow(
            RedstartUiState(
                isConnected = true,
                sessionId = "sess-conc-2",
                isGenerating = true,
                isDrivingMode = true,
                items = listOf(perm1),
            ),
        )
        val stopSpeechCount2 = AtomicInteger(0)
        lateinit var engine2: DrivingModeV2Engine
        engine2 = DrivingModeV2Engine(
            state = state2,
            earcons = FakeEarconSink(),
            bargeIn = FakeBargeInController(),
            callbacks = DrivingModeV2Callbacks(
                isAppInForeground = { true },
                hasRecordAudioPermission = { true },
                hasActiveSpeech = { true },
                onStartListening = {},
                onCancelListening = {},
                onStopSpeaking = { stopSpeechCount2.incrementAndGet() },
                onStopElicitationSpeech = { stopSpeechCount2.incrementAndGet() },
                onSpeakElicitation = {
                    // Simulate concurrent pause while TTS call is in flight.
                    state2.update { it.copy(drivingModePaused = true) }
                    engine2.onPauseChanged(paused = true)
                },
                onCancelTurn = {},
                onResolvePermission = { _, _, _ -> },
                onResolveElicitation = { _, _, _ -> },
                onScheduleRelistenForElicitation = {},
            ),
        )
        engine2.onInteractiveItemsChanged(state2.value.items, state2.value.sessionId)
        assertTrue("Stale TTS started concurrently with pause must be stopped", stopSpeechCount2.get() >= 1)
    }

    @Test
    fun crossThreadStartPushToTalkVsCancelPushToTalkNeverWedgesIsListening() {
        val app = ApplicationProvider.getApplicationContext<Application>()
        shadowOf(app).grantPermissions(Manifest.permission.RECORD_AUDIO)
        registerFakeRecognitionService(app)
        val scope = TestScope(StandardTestDispatcher())
        val earcons = FakeEarconSink()
        val bargeIn = FakeBargeInController()
        val state = MutableStateFlow(
            RedstartUiState(
                isConnected = true,
                sessionId = "sess-wedge",
                isGenerating = true,
                voiceRepliesEnabled = true,
                handsFreeEnabled = true,
                pttAutoSendEnabled = true,
                isDrivingMode = true,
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
        val mainLooper = shadowOf(Looper.getMainLooper())
        TurnActionBridge.resetForTest(defaultForeground = true)
        try {
            // Pause Main looper so queued runOnMain tasks execute in deterministic order.
            mainLooper.pause()

            // Background thread starts PTT: sets state.isListening = true and queues voice.startListening on Main
            // while voice.state.value.isListening is still false.
            val started = CountDownLatch(1)
            val bgStart = Thread {
                coordinator.startPushToTalk(allowRawAudio = false, continuousUntilStopped = false, keepListeningOnSilence = true)
                started.countDown()
            }
            bgStart.start()
            assertTrue(started.await(2, TimeUnit.SECONDS))
            bgStart.join(2_000)
            assertTrue("Optimistic state.isListening is true before Main drains", state.value.isListening)
            assertFalse("voice.state.isListening is still false before Main drains", voice.state.value.isListening)

            // Simulate the exact CONC-R3-2 race: cancelListening bumps speechControlGen AFTER startListening
            // while state.isListening is still true (as when cancelPushToTalk cleared state before startPushToTalk set it).
            voice.cancelListening()

            // Drain Main looper: startListening sees speechControlGen mismatch and aborts via onAborted,
            // and cancelListening updates voice._state (still false -> StateFlow deduplicates).
            mainLooper.idle()

            assertFalse("RedstartUiState.isListening must NOT stay permanently wedged true", state.value.isListening)
            assertFalse(voice.state.value.isListening)
            assertTrue("Barge-in must re-arm once listening wedge is cleared during generation", bargeIn.isMonitoring)

            // Sub-case 2: startPushToTalk after voice.release() must also never leave state.isListening wedged true.
            voice.release()
            coordinator.startPushToTalk(allowRawAudio = false)
            mainLooper.idle()
            assertFalse("Released VoiceController must not leave state.isListening wedged true", state.value.isListening)
        } finally {
            coordinator.release()
            voice.release()
            TurnActionBridge.resetForTest(defaultForeground = false)
        }
    }

    @Test
    fun failedPermissionRevertIsScopedToSessionIdAndSelectSessionGen() {
        val app = ApplicationProvider.getApplicationContext<Application>()
        val vm = RedstartViewModel(app)
        try {
            val stateField = RedstartViewModel::class.java.getDeclaredField("_state").apply { isAccessible = true }
            @Suppress("UNCHECKED_CAST")
            val stateFlow = stateField.get(vm) as MutableStateFlow<RedstartUiState>
            val selectGenField = RedstartViewModel::class.java.getDeclaredField("selectSessionGen").apply { isAccessible = true }
            val selectGen = selectGenField.get(vm) as AtomicLong
            val submitMethod = RedstartViewModel::class.java.declaredMethods
                .first { it.name.startsWith("submitPermissionResponse") }
                .apply { isAccessible = true }

            val allowOnce = PermissionOption("once", "Allow once", "allow_once")
            val deny = PermissionOption("deny", "Deny", "reject_once")
            val permSessA = TimelineItem.Permission(
                id = "p-a-1",
                requestId = 1uL,
                title = "Session A command",
                options = listOf(allowOnce, deny),
                resolvedLabel = "Allowed",
            )
            stateFlow.value = RedstartUiState(
                isConnected = true,
                sessionId = "sess-A",
                isDrivingMode = true,
                items = listOf(permSessA),
            )

            // Launch failing RPC for Session A's permission #1 and hold until Session B is active.
            val rpcStarted = CountDownLatch(1)
            val allowFailure = CountDownLatch(1)
            val parentJob = vm.viewModelScope.coroutineContext[Job]!!
            val jobsBefore = parentJob.children.toSet()
            val failingRpc: suspend () -> Unit = {
                rpcStarted.countDown()
                allowFailure.await(3, TimeUnit.SECONDS)
                throw IllegalStateException("network reset")
            }
            submitMethod.invoke(vm, 1L, failingRpc)
            assertTrue("RPC coroutine must start", rpcStarted.await(2, TimeUnit.SECONDS))
            val rpcJob = (parentJob.children.toSet() - jobsBefore).single()

            // Switch to Session B on the SAME WebSocket connection (connectionEpoch unchanged, selectSessionGen bumped).
            selectGen.incrementAndGet()
            val permSessBResolved = TimelineItem.Permission(
                id = "p-b-1",
                requestId = 1uL,
                title = "Session B already-resolved command",
                options = listOf(allowOnce, deny),
                resolvedLabel = "Allowed",
            )
            val permSessBActive = TimelineItem.Permission(
                id = "p-b-2",
                requestId = 2uL,
                title = "Session B active command",
                options = listOf(allowOnce, deny),
            )
            stateFlow.value = RedstartUiState(
                isConnected = true,
                sessionId = "sess-B",
                isDrivingMode = true,
                items = listOf(permSessBResolved, permSessBActive),
            )

            // Allow Session A's RPC to fail and wait deterministically for the coroutine to finish.
            allowFailure.countDown()
            runBlocking { rpcJob.join() }

            val afterSwitch = stateFlow.value
            assertEquals("sess-B", afterSwitch.sessionId)
            val sessBPerm1 = afterSwitch.items.filterIsInstance<TimelineItem.Permission>().first { it.requestId == 1uL }
            assertEquals("Session A failure must NEVER revert Session B's permission #1", "Allowed", sessBPerm1.resolvedLabel)
            assertNull("Session A failure must NEVER clobber Session B's banner", afterSwitch.bannerMessage)

            // Same-session failure MUST still revert the permission and show error banner.
            val sameStarted = CountDownLatch(1)
            val allowSameFail = CountDownLatch(1)
            val jobsBeforeSame = parentJob.children.toSet()
            val failingSameSession: suspend () -> Unit = {
                sameStarted.countDown()
                allowSameFail.await(3, TimeUnit.SECONDS)
                throw IllegalStateException("agent timeout")
            }
            submitMethod.invoke(vm, 1L, failingSameSession)
            assertTrue("Same-session RPC coroutine must start", sameStarted.await(2, TimeUnit.SECONDS))
            val sameSessionJob = (parentJob.children.toSet() - jobsBeforeSame).single()
            allowSameFail.countDown()
            runBlocking { sameSessionJob.join() }

            val reverted = stateFlow.value.items.filterIsInstance<TimelineItem.Permission>().first { it.requestId == 1uL }
            assertNull("Same-session RPC failure must revert permission resolution", reverted.resolvedLabel)
            assertTrue(stateFlow.value.bannerMessage?.contains("Failed sending permission response") == true)
        } finally {
            val clearMethod = androidx.lifecycle.ViewModel::class.java.getDeclaredMethod("onCleared").apply { isAccessible = true }
            clearMethod.invoke(vm)
        }
    }
}
