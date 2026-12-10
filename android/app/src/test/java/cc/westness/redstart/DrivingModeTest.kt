package cc.westness.redstart

import android.app.Activity
import android.view.View
import androidx.compose.foundation.layout.size
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.runtime.snapshots.Snapshot
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.compositeOver
import androidx.compose.ui.graphics.luminance
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.test.SemanticsMatcher
import androidx.compose.ui.test.assertIsDisplayed
import androidx.compose.ui.test.junit4.createComposeRule
import androidx.compose.ui.test.onNodeWithContentDescription
import androidx.compose.ui.test.performClick
import androidx.compose.ui.test.performTouchInput
import androidx.compose.ui.test.swipeUp
import androidx.compose.ui.unit.dp
import androidx.core.view.WindowCompat
import cc.westness.redstart.ui.theme.RedstartTheme
import cc.westness.redstart.ui.theme.ThemePreference
import cc.westness.redstart.ui.theme.redstartColorScheme
import kotlin.math.max
import kotlin.math.min
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.update
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner

@RunWith(RobolectricTestRunner::class)
class DrivingModeTest {
    @get:Rule
    @Suppress("DEPRECATION")
    val composeRule = createComposeRule()

    @Test
    fun coordinatorSnapshotsTemporarilyEnablesHandsFreeAndRestoresOnExit() {
        val state = MutableStateFlow(
            RedstartUiState(
                isConnected = true,
                sessionId = "sess-1",
                voiceRepliesEnabled = false,
                handsFreeEnabled = false,
                pttAutoSendEnabled = false,
            ),
        )
        var starts = 0
        var cancels = 0
        var stopSpeaks = 0
        val coordinator = DrivingModeCoordinator(
            state = state,
            callbacks = DrivingModeCallbacks(
                onStartListening = {
                    starts++
                    state.update { it.copy(isListening = true) }
                },
                onStopListening = {},
                onCancelListening = {
                    cancels++
                    state.update { it.copy(isListening = false) }
                },
                onStopSpeaking = {
                    stopSpeaks++
                    state.update { it.copy(isSpeaking = false) }
                },
                onCancelTurn = {},
            ),
        )

        assertTrue(coordinator.enter())
        assertEquals(1, starts)
        assertTrue(state.value.isDrivingMode)
        assertTrue(state.value.voiceRepliesEnabled)
        assertTrue(state.value.handsFreeEnabled)
        assertTrue(state.value.pttAutoSendEnabled)

        // Idempotent second enter must not overwrite saved pre-driving preferences.
        assertTrue(coordinator.enter())
        assertEquals(1, starts)

        coordinator.exit()
        assertEquals(1, cancels)
        assertEquals(1, stopSpeaks)
        assertFalse(state.value.isDrivingMode)
        assertFalse(state.value.drivingModePaused)
        assertFalse(state.value.voiceRepliesEnabled)
        assertFalse(state.value.handsFreeEnabled)
        assertFalse(state.value.pttAutoSendEnabled)
    }

    @Test
    fun coordinatorRefusesEntryWhenDisconnectedAndHandlesTapActionsSafely() {
        val state = MutableStateFlow(RedstartUiState(isConnected = false, sessionId = null))
        var starts = 0
        var stops = 0
        var cancels = 0
        var stopSpeaks = 0
        var cancelTurns = 0
        val coordinator = DrivingModeCoordinator(
            state = state,
            callbacks = DrivingModeCallbacks(
                onStartListening = { starts++; state.update { it.copy(isListening = true) } },
                onStopListening = { stops++; state.update { it.copy(isListening = false) } },
                onCancelListening = { cancels++; state.update { it.copy(isListening = false) } },
                onStopSpeaking = { stopSpeaks++; state.update { it.copy(isSpeaking = false) } },
                onCancelTurn = { cancelTurns++ },
            ),
        )

        assertFalse(coordinator.enter())
        assertFalse(state.value.isDrivingMode)
        assertTrue(state.value.bannerMessage?.contains("Connect") == true)

        // Connect and enter while generating: should not start listening yet.
        state.update { it.copy(isConnected = true, sessionId = "s1", isGenerating = true) }
        assertTrue(coordinator.enter())
        assertEquals(0, starts)

        // Canvas tap while thinking must NOT cancel the turn; primary button DOES cancel it.
        coordinator.handleTap(allowCancelTurn = false)
        assertEquals(0, cancelTurns)
        coordinator.handleTap(allowCancelTurn = true)
        assertEquals(1, cancelTurns)

        // Speaking barge-in: tap stops TTS, unpauses, and immediately listens.
        state.update { it.copy(isGenerating = false, isSpeaking = true, drivingModePaused = true) }
        coordinator.handleTap(allowCancelTurn = false)
        assertEquals(1, stopSpeaks)
        assertEquals(1, starts)
        assertFalse(state.value.drivingModePaused)

        // Listening tap sends immediately.
        coordinator.handleTap(allowCancelTurn = false)
        assertEquals(1, stops)

        // Pause while listening cancels mic; unpause while idle restarts mic.
        state.update { it.copy(isListening = true) }
        coordinator.togglePause()
        assertTrue(state.value.drivingModePaused)
        assertEquals(1, cancels)

        coordinator.togglePause()
        assertFalse(state.value.drivingModePaused)
        assertEquals(2, starts)
    }

    @Test
    fun autoRelistenRespectsPauseAndForegroundState() {
        val activeDriving = RedstartUiState(
            isConnected = true,
            sessionId = "s1",
            handsFreeEnabled = true,
            isDrivingMode = true,
            drivingModePaused = false,
        )
        assertTrue(canAutoRelistenAfterSpeech(activeDriving, isAppInForeground = true))
        assertFalse(canAutoRelistenAfterSpeech(activeDriving, isAppInForeground = false))
        assertFalse(canAutoRelistenAfterSpeech(activeDriving.copy(drivingModePaused = true), isAppInForeground = true))
        assertFalse(canAutoRelistenAfterSpeech(activeDriving.copy(isGenerating = true), isAppInForeground = true))
        assertFalse(canAutoRelistenAfterSpeech(activeDriving.copy(isSpeaking = true), isAppInForeground = true))
    }

    @Test
    fun oscilloscopeMathHandlesExtremeInputsAndEdgeTaper() {
        assertEquals(0f, DrivingOscilloscopeMath.normalizeRmsDb(Float.NaN), 0.0001f)
        assertEquals(0f, DrivingOscilloscopeMath.normalizeRmsDb(-5f), 0.0001f)
        assertEquals(1f, DrivingOscilloscopeMath.normalizeRmsDb(20f), 0.0001f)

        val fastAttack = DrivingOscilloscopeMath.smoothAmplitude(0.1f, 0.9f, 0.016f)
        val slowRelease = DrivingOscilloscopeMath.smoothAmplitude(0.9f, 0.1f, 0.016f)
        assertTrue(fastAttack - 0.1f > 0.9f - slowRelease)
        assertEquals(0f, DrivingOscilloscopeMath.smoothAmplitude(Float.NaN, Float.POSITIVE_INFINITY, 0.016f), 0.0001f)

        for (phase in DrivingPhase.entries) {
            val env = DrivingOscilloscopeMath.targetEnvelope(phase, 0.7f, 1.25f)
            assertTrue("Envelope must be finite and in [0,1] for $phase", env.isFinite() && env in 0f..1f)
            assertEquals(0f, DrivingOscilloscopeMath.sampleWaveY(0f, phase, env, 1.25f, 0), 0.0001f)
            assertEquals(0f, DrivingOscilloscopeMath.sampleWaveY(1f, phase, env, 1.25f, 0), 0.0001f)
            val mid = DrivingOscilloscopeMath.sampleWaveY(0.5f, phase, env, 1.25f, 0)
            assertTrue("Wave sample must be finite and in [-1,1] for $phase", mid.isFinite() && mid in -1f..1f)
        }

        // Stillness-first invariant: quiet/idle phases and silent listening produce zero wave deflection.
        for (quietPhase in listOf(
            DrivingPhase.READY,
            DrivingPhase.PAUSED,
            DrivingPhase.DISCONNECTED,
            DrivingPhase.THINKING,
            DrivingPhase.NEEDS_INPUT,
            DrivingPhase.LISTENING,
        )) {
            assertEquals(
                "Expected flat zero envelope during silence for $quietPhase",
                0f,
                DrivingOscilloscopeMath.targetEnvelope(quietPhase, 0f, 1.25f),
                0.0001f,
            )
        }
        assertTrue(DrivingOscilloscopeMath.targetEnvelope(DrivingPhase.LISTENING, 0.7f, 1.25f) > 0.4f)
        assertTrue(DrivingOscilloscopeMath.targetEnvelope(DrivingPhase.SPEAKING, 0f, 1.25f) > 0.1f)
    }

    @Test
    fun swipeUpGestureHelpersClassifyVerticalVsHorizontalDrags() {
        assertTrue(isDrivingModeSwipeUp(upwardPx = 120f, horizontalDeltaPx = 15f, thresholdPx = 100f))
        assertFalse(isDrivingModeSwipeUp(upwardPx = 80f, horizontalDeltaPx = 0f, thresholdPx = 100f))
        assertFalse(isDrivingModeSwipeUp(upwardPx = 120f, horizontalDeltaPx = 120f, thresholdPx = 100f))
        assertFalse(isDrivingModeSwipeUp(upwardPx = -120f, horizontalDeltaPx = 0f, thresholdPx = 100f))

        assertEquals(0f, drivingModeSwipeProgress(10f, 0f, slopPx = 20f, thresholdPx = 100f), 0.0001f)
        assertEquals(0.5f, drivingModeSwipeProgress(60f, 0f, slopPx = 20f, thresholdPx = 100f), 0.0001f)
        assertEquals(1f, drivingModeSwipeProgress(140f, 0f, slopPx = 20f, thresholdPx = 100f), 0.0001f)
    }

    @Test
    fun drivingModeOverlayRendersZeroVisibleTextAndDispatchesControls() {
        var canvasTaps = 0
        var primaryTaps = 0
        var pauseTaps = 0
        var exits = 0

        composeRule.mainClock.autoAdvance = false
        composeRule.setContent {
            RedstartTheme {
                DrivingModeOverlay(
                    phase = DrivingPhase.LISTENING,
                    voiceRmsDb = 7.5f,
                    isPaused = false,
                    onCanvasTap = { canvasTaps++ },
                    onPrimaryTap = { primaryTaps++ },
                    onTogglePause = { pauseTaps++ },
                    onExit = { exits++ },
                )
            }
        }
        composeRule.mainClock.advanceTimeBy(64L)

        // Glanceable 1-2 word state indicator only: no chat transcripts or extra text nodes.
        val visibleTexts = composeRule.onAllNodes(SemanticsMatcher.keyIsDefined(SemanticsProperties.Text))
            .fetchSemanticsNodes()
            .flatMap { it.config[SemanticsProperties.Text] }
            .map { it.text }
        assertEquals(listOf("Listening"), visibleTexts)

        composeRule.onNodeWithContentDescription("Driving mode listening").assertIsDisplayed()
        composeRule.onNodeWithContentDescription("Audio oscilloscope, tap to send").assertIsDisplayed().performClick()
        composeRule.onNodeWithContentDescription("Send voice message").assertIsDisplayed().performClick()
        composeRule.onNodeWithContentDescription("Pause hands-free listening").assertIsDisplayed().performClick()
        composeRule.onNodeWithContentDescription("Exit driving mode").assertIsDisplayed().performClick()
        composeRule.mainClock.advanceTimeBy(64L)

        assertEquals(1, canvasTaps)
        assertEquals(1, primaryTaps)
        assertEquals(1, pauseTaps)
        assertEquals(1, exits)
    }

    @Test
    fun composerMicSwipeUpEntersDrivingModeWithoutTriggeringPtt() {
        var pttPresses = 0
        var pttReleases = 0
        var drivingEntries = 0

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
                    onPttPress = { pttPresses++; true },
                    onPttRelease = { pttReleases++ },
                    onEnterDrivingMode = { drivingEntries++ },
                )
            }
        }

        composeRule.onNodeWithContentDescription("Hold to talk").performTouchInput {
            swipeUp(
                startY = center.y,
                endY = center.y - 260f,
                durationMillis = 80L,
            )
        }
        composeRule.waitForIdle()

        assertEquals(1, drivingEntries)
        assertEquals(0, pttPresses)
        assertEquals(0, pttReleases)
    }

    @Test
    fun resolveDrivingPhasePrioritizesConnectionListeningSpeakingAndPendingInput() {
        val pendingItems = listOf(
            TimelineItem.Permission(
                id = "p1",
                requestId = 1uL,
                title = "Approve?",
                options = emptyList(),
                resolvedLabel = null,
            ),
        )
        assertTrue(hasUnresolvedInteractiveItem(pendingItems))
        assertEquals(
            DrivingPhase.DISCONNECTED,
            resolveDrivingPhase(false, true, true, true, true, true, false),
        )
        assertEquals(
            DrivingPhase.LISTENING,
            resolveDrivingPhase(true, true, true, true, true, true, false),
        )
        assertEquals(
            DrivingPhase.SPEAKING,
            resolveDrivingPhase(true, true, false, true, true, true, false),
        )
        assertEquals(
            DrivingPhase.NEEDS_INPUT,
            resolveDrivingPhase(true, true, false, false, true, true, false),
        )
        assertEquals(
            DrivingPhase.THINKING,
            resolveDrivingPhase(true, true, false, false, true, false, false),
        )
        assertEquals(
            DrivingPhase.PAUSED,
            resolveDrivingPhase(true, true, false, false, false, false, true),
        )
        assertEquals(
            DrivingPhase.READY,
            resolveDrivingPhase(true, true, false, false, false, false, false),
        )
    }

    @Test
    fun alwaysListeningAccumulatorSurvivesSilenceAndAutoSendsFirstUtterance() {
        val acc = ContinuousSpeechAccumulator()
        acc.reset(continuous = false, keepListeningOnSilence = true)

        // Survives arbitrary silence timeouts without dropping out of Driving Mode listening.
        repeat(MAX_CONSECUTIVE_EMPTY_RESTARTS + 10) {
            assertTrue(acc.recordSilenceAndShouldRestart())
        }
        // Empty OEM onResults("") during silence keeps listening.
        assertEquals(null, acc.onSegmentResult(""))
        assertEquals(350L, acc.silenceRestartDelayMs())

        // First real spoken utterance finishes immediately so it auto-sends without holding a button.
        assertEquals("run the tests", acc.onSegmentResult("run the tests"))

        // Explicit stop request terminates silence restarts cleanly.
        acc.reset(continuous = false, keepListeningOnSilence = true)
        acc.requestStop()
        assertFalse(acc.recordSilenceAndShouldRestart())
        assertEquals("", acc.onSegmentResult(""))
    }

    @Test
    fun drivingModePaletteMatchesCurrentAgentBrandColorScheme() {
        assertEquals(Color(0xFF8B5CF6), paletteForDrivingPhase(DrivingPhase.LISTENING, "qwen").primary)
        assertEquals(Color(0xFFD97757), paletteForDrivingPhase(DrivingPhase.LISTENING, "claude").primary)
        assertEquals(Color(0xFF10A37F), paletteForDrivingPhase(DrivingPhase.LISTENING, "codex").primary)
        assertEquals(Color(0xFF4285F4), paletteForDrivingPhase(DrivingPhase.LISTENING, "gemini").primary)
        assertEquals(Color(0xFF06B6D4), paletteForDrivingPhase(DrivingPhase.LISTENING, "opencode").primary)
        assertEquals(Color(0xFFEAB308), paletteForDrivingPhase(DrivingPhase.LISTENING, "goose").primary)
        assertEquals(Color(0xFFEC4899), paletteForDrivingPhase(DrivingPhase.LISTENING, "omp").primary)
        assertEquals(Color(0xFFEC4899), paletteForDrivingPhase(DrivingPhase.LISTENING, "omp-work").primary)
        assertEquals(Color(0xFFDD633A), paletteForDrivingPhase(DrivingPhase.LISTENING, "composer").primary)
        assertEquals(Color(0xFFDD633A), paletteForDrivingPhase(DrivingPhase.LISTENING, "agy").primary)

        // Different agents get distinct tinted dark cockpit backgrounds while staying OLED-dark.
        val qwenBg = drivingSurfaceColorsFor("qwen").background
        val codexBg = drivingSurfaceColorsFor("codex").background
        assertFalse(qwenBg == codexBg)
        assertTrue(qwenBg.red < 0.2f && qwenBg.green < 0.2f && qwenBg.blue < 0.25f)
    }

    private fun wcagContrastRatio(a: Color, b: Color): Float {
        val l1 = max(a.luminance(), b.luminance())
        val l2 = min(a.luminance(), b.luminance())
        return (l1 + 0.05f) / (l2 + 0.05f)
    }

    @Test
    fun alwaysListeningAccumulatorBacksOffRapidFailuresAndPreservesPartialsOnSilence() {
        val acc = ContinuousSpeechAccumulator()
        acc.reset(continuous = false, keepListeningOnSilence = true)

        // Rapid failures apply exponential backoff and trip circuit breaker on the 5th failure.
        val expectedDelays = listOf(700L, 1_500L, 3_000L, 3_000L)
        for (expectedDelay in expectedDelays) {
            assertTrue(acc.recordSilenceAndShouldRestart(rapidFailure = true))
            assertEquals(expectedDelay, acc.silenceRestartDelayMs())
        }
        assertFalse(acc.recordSilenceAndShouldRestart(rapidFailure = true))

        // A healthy silence resets backoff back to 350ms so genuine Driving Mode silence survives.
        acc.reset(continuous = false, keepListeningOnSilence = true)
        assertTrue(acc.recordSilenceAndShouldRestart(rapidFailure = true))
        assertEquals(700L, acc.silenceRestartDelayMs())
        assertTrue(acc.recordSilenceAndShouldRestart(rapidFailure = false))
        assertEquals(350L, acc.silenceRestartDelayMs())

        // Non-empty partial transcript must NOT be swallowed by silence restart.
        acc.updatePartial("run the test suite")
        assertFalse(acc.recordSilenceAndShouldRestart(rapidFailure = false))
        assertEquals("run the test suite", acc.combinedText())
    }

    @Test
    fun redstartThemeOnPrimaryMeetsContrastAcrossAllAgentsInDarkAndLightMode() {
        val agents = listOf("agy", "qwen", "claude", "codex", "gemini", "opencode", "goose", "omp")
        for (agent in agents) {
            for (dark in listOf(true, false)) {
                val scheme = redstartColorScheme(darkTheme = dark, agentId = agent)
                val ratio = wcagContrastRatio(scheme.primary, scheme.onPrimary)
                assertTrue(
                    "Expected primary/onPrimary contrast >= 3.0 for $agent (dark=$dark), got $ratio",
                    ratio >= 3.0f,
                )
            }
        }
        // Bright agents (Goose yellow/gold, OpenCode cyan) must pick dark onPrimary (>= 4.5:1).
        for (brightAgent in listOf("goose", "opencode")) {
            for (dark in listOf(true, false)) {
                val scheme = redstartColorScheme(darkTheme = dark, agentId = brightAgent)
                val ratio = wcagContrastRatio(scheme.primary, scheme.onPrimary)
                assertTrue(
                    "Expected primary/onPrimary contrast >= 4.5 for $brightAgent (dark=$dark), got $ratio",
                    ratio >= 4.5f,
                )
            }
        }
    }

    @Test
    fun drivingModePausedAndAllPhasesMeetWcagIconContrastForEveryAgent() {
        val agents = listOf("agy", "qwen", "claude", "codex", "gemini", "opencode", "goose", "omp")
        for (agent in agents) {
            val surfaces = drivingSurfaceColorsFor(agent)
            val paused = paletteForDrivingPhase(DrivingPhase.PAUSED, agent)
            val pausedOnSurface = wcagContrastRatio(paused.primary, surfaces.surface)
            val pausedOnBg = wcagContrastRatio(paused.primary, surfaces.background)
            assertTrue(
                "Expected PAUSED contrast >= 4.5 on surface for $agent, got $pausedOnSurface",
                pausedOnSurface >= 4.5f,
            )
            assertTrue(
                "Expected PAUSED contrast >= 5.0 on background for $agent, got $pausedOnBg",
                pausedOnBg >= 5.0f,
            )
            for (phase in DrivingPhase.entries) {
                val palette = paletteForDrivingPhase(phase, agent)
                val ratio = wcagContrastRatio(palette.primary, surfaces.surface)
                assertTrue(
                    "Expected $phase contrast >= 3.0 on surface for $agent, got $ratio",
                    ratio >= 3.0f,
                )
            }
        }
    }

    @Test
    fun drivingModeStillHorizonLinesMeetWcagNonTextContrastForAllAgentsAndPhases() {
        val agents = listOf("agy", "qwen", "claude", "codex", "gemini", "opencode", "goose", "omp")
        for (agent in agents) {
            val surfaces = drivingSurfaceColorsFor(agent)
            for (phase in DrivingPhase.entries) {
                val palette = paletteForDrivingPhase(phase, agent)
                val coreAlpha = stillHorizonMinimumCoreAlpha(phase)
                val bgWithAmbientGlow = palette.ambient.copy(alpha = 0.10f).compositeOver(surfaces.background)
                val lineOverGlow = palette.primary.copy(alpha = coreAlpha).compositeOver(bgWithAmbientGlow)
                val lineOverBg = palette.primary.copy(alpha = coreAlpha).compositeOver(surfaces.background)

                val contrastOverGlow = wcagContrastRatio(lineOverGlow, bgWithAmbientGlow)
                val contrastOverBg = wcagContrastRatio(lineOverBg, surfaces.background)
                assertTrue(
                    "Expected still-horizon contrast >= 3.0 over ambient glow for $agent/$phase (alpha=$coreAlpha), got $contrastOverGlow",
                    contrastOverGlow >= 3.0f,
                )
                assertTrue(
                    "Expected still-horizon contrast >= 3.0 over background for $agent/$phase (alpha=$coreAlpha), got $contrastOverBg",
                    contrastOverBg >= 3.0f,
                )
            }
        }
    }

    @Test
    fun oscilloscopeDoesNotFreezeOnSameFrameWakeUpAndSettlesToZeroFpsIdle() {
        var phase by mutableStateOf(DrivingPhase.LISTENING)
        var voiceRmsDb by mutableFloatStateOf(8f)
        var frameCount = 0
        var lastAmplitude = 0f
        var lastTimeSec = 0f
        var wakeMode = 0 // 1 = wake with voice on zero-hit, 2 = wake with SPEAKING on zero-hit
        var triggeredWake = false

        composeRule.mainClock.autoAdvance = false
        composeRule.setContent {
            DrivingModeOscilloscope(
                phase = phase,
                voiceRmsDb = voiceRmsDb,
                modifier = Modifier.size(320.dp, 180.dp),
                onFrameSample = { amp, t ->
                    frameCount++
                    lastAmplitude = amp
                    lastTimeSec = t
                    if (amp == 0f && !triggeredWake && wakeMode != 0) {
                        triggeredWake = true
                        if (wakeMode == 1) {
                            voiceRmsDb = 8f
                        } else if (wakeMode == 2) {
                            phase = DrivingPhase.SPEAKING
                        }
                    }
                },
            )
        }

        // 1. Ramp up amplitude while speaking in LISTENING.
        repeat(10) { composeRule.mainClock.advanceTimeByFrame() }
        assertTrue("Expected amplitude to rise while speaking, got $lastAmplitude", lastAmplitude > 0.15f)

        // 2. Drop audio to silence and wake up with voice on the EXACT frame amplitude snaps to 0f.
        wakeMode = 1
        triggeredWake = false
        voiceRmsDb = 0f
        var guard = 0
        while (!triggeredWake && guard < 300) {
            composeRule.mainClock.advanceTimeByFrame()
            guard++
        }
        assertTrue("Expected amplitude to decay to 0f and trigger same-frame voice wake-up", triggeredWake)
        val timeAtVoiceWake = lastTimeSec
        repeat(10) { composeRule.mainClock.advanceTimeByFrame() }
        assertTrue(
            "Oscilloscope froze after same-frame voice wake-up: amp=$lastAmplitude time=$lastTimeSec",
            lastAmplitude > 0.10f && lastTimeSec > timeAtVoiceWake,
        )

        // 3. Repeat same-frame wake-up transitioning from quiet LISTENING decay straight into SPEAKING.
        wakeMode = 2
        triggeredWake = false
        voiceRmsDb = 0f
        guard = 0
        while (!triggeredWake && guard < 300) {
            composeRule.mainClock.advanceTimeByFrame()
            guard++
        }
        assertTrue("Expected amplitude to decay to 0f and trigger same-frame SPEAKING wake-up", triggeredWake)
        val timeAtSpeakingWake = lastTimeSec
        repeat(10) { composeRule.mainClock.advanceTimeByFrame() }
        assertTrue(
            "Oscilloscope froze after same-frame SPEAKING transition: amp=$lastAmplitude time=$lastTimeSec",
            lastAmplitude > 0.05f && lastTimeSec > timeAtSpeakingWake,
        )

        // 4. Transition to READY and let residual amplitude decay cleanly to 0 FPS idle rest.
        wakeMode = 0
        phase = DrivingPhase.READY
        voiceRmsDb = 0f
        guard = 0
        while (lastAmplitude > 0f && guard < 300) {
            composeRule.mainClock.advanceTimeByFrame()
            guard++
        }
        assertEquals(0f, lastAmplitude, 0.0001f)
        // Allow recomposition to observe hasResidualAmplitude == false and cancel LaunchedEffect.
        repeat(2) { composeRule.mainClock.advanceTimeByFrame() }
        val settledFrameCount = frameCount
        repeat(20) { composeRule.mainClock.advanceTimeByFrame() }
        assertEquals("Expected 0 FPS idle rest after settling to 0f", settledFrameCount, frameCount)

        // 5. Waking from 0 FPS idle rest when voice rises in LISTENING must resume immediately.
        composeRule.runOnUiThread {
            phase = DrivingPhase.LISTENING
            voiceRmsDb = 8f
        }
        Snapshot.sendApplyNotifications()
        repeat(8) { composeRule.mainClock.advanceTimeByFrame() }
        assertTrue("Expected oscilloscope to wake from 0 FPS idle rest, got amp=$lastAmplitude", lastAmplitude > 0.10f)
        assertTrue("Expected frames to resume after wake-up", frameCount > settledFrameCount)
    }

    @Test
    fun drivingModeOverlayForcesDarkSystemBarsInLightThemeAndRestoresOnExit() {
        var isDriving by mutableStateOf(false)
        var themePref by mutableStateOf(ThemePreference.LIGHT)
        var agentId by mutableStateOf("agy")
        var hostView: View? = null

        composeRule.setContent {
            RedstartTheme(preference = themePref, agentId = agentId) {
                hostView = LocalView.current
                if (isDriving) {
                    DrivingModeOverlay(
                        phase = DrivingPhase.READY,
                        voiceRmsDb = 0f,
                        isPaused = false,
                        agentId = agentId,
                        onCanvasTap = {},
                        onPrimaryTap = {},
                        onTogglePause = {},
                        onExit = { isDriving = false },
                    )
                }
            }
        }
        composeRule.waitForIdle()

        val view = checkNotNull(hostView)
        val window = checkNotNull((view.context as? Activity)?.window)
        val controller = WindowCompat.getInsetsController(window, view)

        // Light theme starts with light status/nav bars (dark icons).
        assertTrue(controller.isAppearanceLightStatusBars)
        assertTrue(controller.isAppearanceLightNavigationBars)

        // Entering Driving Mode forces light icons (isAppearanceLight* = false) over OLED dark backdrop.
        composeRule.runOnIdle { isDriving = true }
        composeRule.waitForIdle()
        assertFalse(controller.isAppearanceLightStatusBars)
        assertFalse(controller.isAppearanceLightNavigationBars)

        // Parent theme recomposition (e.g. agent switch) while Driving Mode is open must NOT revert bars.
        composeRule.runOnIdle { agentId = "qwen" }
        composeRule.waitForIdle()
        assertFalse(controller.isAppearanceLightStatusBars)
        assertFalse(controller.isAppearanceLightNavigationBars)

        // Exiting Driving Mode restores Light theme dark icons.
        composeRule.runOnIdle { isDriving = false }
        composeRule.waitForIdle()
        assertTrue(controller.isAppearanceLightStatusBars)
        assertTrue(controller.isAppearanceLightNavigationBars)

        // Entering in Dark theme, switching to Light theme while open, then exiting must restore Light theme bars.
        composeRule.runOnIdle { themePref = ThemePreference.DARK }
        composeRule.waitForIdle()
        assertFalse(controller.isAppearanceLightStatusBars)
        assertFalse(controller.isAppearanceLightNavigationBars)

        composeRule.runOnIdle { isDriving = true }
        composeRule.waitForIdle()
        composeRule.runOnIdle { themePref = ThemePreference.LIGHT }
        composeRule.waitForIdle()
        assertFalse(controller.isAppearanceLightStatusBars)
        assertFalse(controller.isAppearanceLightNavigationBars)

        composeRule.runOnIdle { isDriving = false }
        composeRule.waitForIdle()
        assertTrue(controller.isAppearanceLightStatusBars)
        assertTrue(controller.isAppearanceLightNavigationBars)
    }
}
