package cc.westness.redstart

import android.content.Context
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.size
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.Rect
import androidx.compose.ui.test.assertIsDisplayed
import androidx.compose.ui.test.junit4.createComposeRule
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performClick
import androidx.compose.ui.unit.dp
import androidx.test.core.app.ApplicationProvider
import cc.westness.redstart.ui.theme.RedstartTheme
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.flow.MutableStateFlow
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config

@RunWith(RobolectricTestRunner::class)
@Config(qualifiers = "w400dp-h800dp")
class FeatureNudgesTest {
    @get:Rule
    @Suppress("DEPRECATION")
    val composeRule = createComposeRule()

    private fun baseEvalContext(
        isConnected: Boolean = true,
        isGenerating: Boolean = false,
        isHandsFreeMode: Boolean = false,
        isListening: Boolean = false,
        hasActiveOverlay: Boolean = false,
        hasPendingInteraction: Boolean = false,
        hasDraftText: Boolean = false,
        hasWorkspaceFiles: Boolean = true,
        hasSlashCommands: Boolean = true,
        itemCount: Int = 2,
        hasDiagramItem: Boolean = false,
        dirtyGitFileCount: Int = 0,
        availableAnchors: Set<NudgeId> = NudgeId.entries.toSet(),
        nowMs: Long = 100_000L,
    ) = NudgeEvaluationContext(
        isConnected = isConnected,
        isGenerating = isGenerating,
        isHandsFreeMode = isHandsFreeMode,
        isListening = isListening,
        hasActiveOverlay = hasActiveOverlay,
        hasPendingInteraction = hasPendingInteraction,
        hasDraftText = hasDraftText,
        hasWorkspaceFiles = hasWorkspaceFiles,
        hasSlashCommands = hasSlashCommands,
        itemCount = itemCount,
        hasDiagramItem = hasDiagramItem,
        dirtyGitFileCount = dirtyGitFileCount,
        availableAnchors = availableAnchors,
        nowMs = nowMs,
    )

    @Test
    fun selectionNeverInterruptsTurnsHandsFreeModeOverlaysOrCooldown() {
        val syncedPrefs = NudgePrefsSnapshot(enabled = true, syncedFromHost = true)
        val unsyncedPrefs = NudgePrefsSnapshot(enabled = true, syncedFromHost = false)

        assertNull(FeatureNudgeStore.selectNextEligibleNudge(unsyncedPrefs, baseEvalContext(), 0L))
        assertNull(FeatureNudgeStore.selectNextEligibleNudge(syncedPrefs, baseEvalContext(isGenerating = true), 0L))
        assertNull(FeatureNudgeStore.selectNextEligibleNudge(syncedPrefs, baseEvalContext(isHandsFreeMode = true), 0L))
        assertNull(FeatureNudgeStore.selectNextEligibleNudge(syncedPrefs, baseEvalContext(isListening = true), 0L))
        assertNull(FeatureNudgeStore.selectNextEligibleNudge(syncedPrefs, baseEvalContext(hasActiveOverlay = true), 0L))
        assertNull(FeatureNudgeStore.selectNextEligibleNudge(syncedPrefs, baseEvalContext(hasPendingInteraction = true), 0L))
        assertNull(FeatureNudgeStore.selectNextEligibleNudge(syncedPrefs, baseEvalContext(hasDraftText = true), 0L))
        assertNull(FeatureNudgeStore.selectNextEligibleNudge(syncedPrefs.copy(enabled = false), baseEvalContext(), 0L))

        // Inside dismiss cooldown -> blocked.
        assertNull(
            FeatureNudgeStore.selectNextEligibleNudge(
                prefs = syncedPrefs,
                ctx = baseEvalContext(nowMs = 110_000L),
                lastDismissedAtMs = 100_000L,
            ),
        )
        // After cooldown -> eligible.
        val next = FeatureNudgeStore.selectNextEligibleNudge(
            prefs = syncedPrefs,
            ctx = baseEvalContext(nowMs = 100_000L + NUDGE_DISMISS_COOLDOWN_MS + 1L),
            lastDismissedAtMs = 100_000L,
        )
        assertEquals(NudgeId.HANDS_FREE_MODE, next?.id)
    }

    @Test
    fun selectionPrioritizesContextualDiagramAndGitActions() {
        val prefs = NudgePrefsSnapshot(enabled = true, syncedFromHost = true)

        val diagramPick = FeatureNudgeStore.selectNextEligibleNudge(
            prefs = prefs,
            ctx = baseEvalContext(hasDiagramItem = true, dirtyGitFileCount = 2),
            lastDismissedAtMs = 0L,
        )
        assertEquals(NudgeId.DIAGRAM_EXPORT, diagramPick?.id)

        val handsFreePick = FeatureNudgeStore.selectNextEligibleNudge(
            prefs = prefs.copy(states = mapOf(NudgeId.DIAGRAM_EXPORT to NudgeTipState.USED)),
            ctx = baseEvalContext(hasDiagramItem = true, dirtyGitFileCount = 3),
            lastDismissedAtMs = 0L,
        )
        assertEquals(NudgeId.HANDS_FREE_MODE, handsFreePick?.id)

        val gitPick = FeatureNudgeStore.selectNextEligibleNudge(
            prefs = prefs.copy(
                states = mapOf(
                    NudgeId.DIAGRAM_EXPORT to NudgeTipState.USED,
                    NudgeId.HANDS_FREE_MODE to NudgeTipState.DISMISSED,
                ),
            ),
            ctx = baseEvalContext(hasDiagramItem = true, dirtyGitFileCount = 3),
            lastDismissedAtMs = 0L,
        )
        assertEquals(NudgeId.GIT_ACTIONS, gitPick?.id)
    }

    @Test
    fun controllerPersistsLocalCacheAndPushesSyncedPatches() {
        val context = ApplicationProvider.getApplicationContext<Context>()
        val prefs = context.getSharedPreferences("feature_nudges_test_prefs", Context.MODE_PRIVATE)
        prefs.edit().clear().commit()

        val pushed = mutableListOf<Map<String, String>>()
        val scope = CoroutineScope(SupervisorJob() + Dispatchers.Unconfined)
        try {
            val controller = FeatureNudgeController(
                store = prefs,
                scope = scope,
                pushPrefs = { patch -> pushed.add(patch) },
                ioDispatcher = Dispatchers.Unconfined,
            )

            // Simulate remote sync arriving via FleetMergeHelpers.
            prefs.edit().apply {
                FeatureNudgeStore.applySyncedPrefsMap(
                    mapOf("tips_enabled" to "true", "tip_host_switcher" to "used"),
                    this,
                )
            }.commit()
            controller.reloadFromLocalCache(markSynced = true)
            assertTrue(controller.prefs.value.syncedFromHost)
            assertEquals(NudgeTipState.USED, controller.prefs.value.stateOf(NudgeId.HOST_SWITCHER))

            controller.dismiss(NudgeId.HANDS_FREE_MODE, nowMs = 50_000L)
            assertEquals(NudgeTipState.DISMISSED, controller.prefs.value.stateOf(NudgeId.HANDS_FREE_MODE))
            assertEquals(50_000L, controller.lastDismissedAtMs)
            assertEquals(mapOf("tip_hands_free_mode" to "dismissed"), pushed.last())

            // Idempotent markUsed does not push twice.
            val beforeCount = pushed.size
            controller.markUsed(NudgeId.FILE_MENTIONS)
            controller.markUsed(NudgeId.FILE_MENTIONS)
            assertEquals(beforeCount + 1, pushed.size)
            assertEquals(mapOf("tip_file_mentions" to "used"), pushed.last())

            controller.setTipsEnabled(false)
            assertFalse(controller.prefs.value.enabled)
            assertEquals(mapOf("tips_enabled" to "false"), pushed.last())

            controller.resetAll()
            assertTrue(controller.prefs.value.enabled)
            val resetPatch = pushed.last()
            assertEquals("true", resetPatch["tips_enabled"])
            for (id in NudgeId.entries) {
                assertEquals("active", resetPatch[id.prefKey])
                assertEquals(NudgeTipState.ACTIVE, controller.prefs.value.stateOf(id))
            }
        } finally {
            scope.cancel()
        }
    }

    @Test
    fun placementClampsWithinViewportAndFlipsAboveBottomAnchor() {
        val bottomAnchor = Rect(left = 300f, top = 720f, right = 360f, bottom = 776f)
        val above = computeNudgePlacement(
            anchorRect = bottomAnchor,
            containerWidthPx = 400,
            containerHeightPx = 800,
            maxCardWidthPx = 300,
            estCardHeightPx = 140,
            marginPx = 12,
            gapPx = 10,
        )
        assertTrue(above.placeAbove)
        assertTrue(above.leftPx >= 12 && above.leftPx + above.cardWidthPx <= 388)
        assertTrue(above.topPx >= 12 && above.topPx < bottomAnchor.top)

        val topAnchor = Rect(left = 12f, top = 20f, right = 64f, bottom = 72f)
        val below = computeNudgePlacement(
            anchorRect = topAnchor,
            containerWidthPx = 400,
            containerHeightPx = 800,
            maxCardWidthPx = 300,
            estCardHeightPx = 140,
            marginPx = 12,
            gapPx = 10,
        )
        assertFalse(below.placeAbove)
        assertTrue(below.topPx >= topAnchor.bottom)
    }

    @Test
    fun placementPrefersLargerSideAndRespectsSafeInsetsOnTightViewports() {
        // With IME/bottom inset eating half the viewport, an anchor near the bottom of the
        // visible area has far more room above than below — must flip above and clear top inset.
        val midBottomAnchor = Rect(left = 200f, top = 360f, right = 260f, bottom = 408f)
        val tight = computeNudgePlacement(
            anchorRect = midBottomAnchor,
            containerWidthPx = 400,
            containerHeightPx = 800,
            maxCardWidthPx = 300,
            estCardHeightPx = 180,
            marginPx = 12,
            gapPx = 10,
            topInsetPx = 48,
            bottomInsetPx = 360,
        )
        assertTrue(tight.placeAbove)
        assertTrue(tight.topPx >= 60)
        assertTrue(tight.topPx + 180 <= midBottomAnchor.top)
    }

    @Test
    fun coachMarkHostRendersAnchoredTooltipAndHandlesDismissAndDisable() {
        val registry = NudgeAnchorRegistry()
        registry.update(NudgeId.HANDS_FREE_MODE, Rect(260f, 520f, 316f, 576f))
        var dismissedId: NudgeId? = null
        var disabledCount = 0

        composeRule.mainClock.autoAdvance = false
        composeRule.setContent {
            RedstartTheme {
                Box(modifier = Modifier.size(360.dp, 640.dp)) {
                    FeatureNudgeCoachMarkHost(
                        prefs = NudgePrefsSnapshot(enabled = true, syncedFromHost = true),
                        evalContext = baseEvalContext(availableAnchors = setOf(NudgeId.HANDS_FREE_MODE)),
                        anchorRegistry = registry,
                        lastDismissedAtMs = 0L,
                        onDismiss = { dismissedId = it },
                        onDisableTips = { disabledCount++ },
                    )
                }
            }
        }

        // Advance past the 350ms settle delay.
        composeRule.mainClock.advanceTimeBy(450L)
        composeRule.waitForIdle()

        composeRule.onNodeWithText("Swipe up for Hands-Free Mode").assertIsDisplayed()
        composeRule.onNodeWithText("Got it").assertIsDisplayed().performClick()
        assertEquals(NudgeId.HANDS_FREE_MODE, dismissedId)

        composeRule.onNodeWithText("Turn off tips").assertIsDisplayed().performClick()
        assertEquals(1, disabledCount)
    }

    @Test
    fun anchorRegistryPreservesVisibleSiblingOnDisposeAndFiltersOffscreenAnchors() {
        val registry = NudgeAnchorRegistry()
        val cardA = Any()
        val cardB = Any()
        val offscreenRect = Rect(left = 20f, top = -200f, right = 300f, bottom = -40f)
        val visibleRect = Rect(left = 20f, top = 180f, right = 300f, bottom = 320f)

        registry.update(NudgeId.DIAGRAM_EXPORT, visibleRect, cardA)
        registry.update(NudgeId.DIAGRAM_EXPORT, offscreenRect, cardB)

        // Viewport resolution picks visible cardA even though cardB registered later offscreen.
        assertEquals(visibleRect, registry.resolveRect(NudgeId.DIAGRAM_EXPORT, 360, 640))
        assertTrue(NudgeId.DIAGRAM_EXPORT in registry.availableIds(360, 640))

        // Disposing cardB does not remove cardA's visible anchor.
        registry.remove(NudgeId.DIAGRAM_EXPORT, cardB)
        assertEquals(visibleRect, registry.resolveRect(NudgeId.DIAGRAM_EXPORT, 360, 640))

        // When only an offscreen card remains, viewport resolution filters it out.
        registry.remove(NudgeId.DIAGRAM_EXPORT, cardA)
        registry.update(NudgeId.DIAGRAM_EXPORT, offscreenRect, cardB)
        assertNull(registry.resolveRect(NudgeId.DIAGRAM_EXPORT, 360, 640))
        assertFalse(NudgeId.DIAGRAM_EXPORT in registry.availableIds(360, 640))

        // Overlay registration tracks modal sheets such as MCP Hub.
        val overlayToken = Any()
        assertFalse(registry.hasRegisteredOverlay)
        registry.registerOverlay(overlayToken)
        assertTrue(registry.hasRegisteredOverlay)
        registry.unregisterOverlay(overlayToken)
        assertFalse(registry.hasRegisteredOverlay)
    }

    @Test
    fun blockingUiStateOverlayCoversHostManagerAuthAndAlertDialogs() {
        assertFalse(hasBlockingUiStateOverlay(RedstartUiState()))
        assertTrue(hasBlockingUiStateOverlay(RedstartUiState(showHostManager = true)))
        assertTrue(hasBlockingUiStateOverlay(RedstartUiState(isLoadingSession = true)))
        assertTrue(hasBlockingUiStateOverlay(RedstartUiState(errorDialogMessage = "Offline")))
        assertTrue(
            hasBlockingUiStateOverlay(
                RedstartUiState(pendingAuthPrompt = PendingAuthPrompt("Sign in", emptyList())),
            ),
        )
        assertTrue(
            hasBlockingUiStateOverlay(
                RedstartUiState(
                    pendingPairingConfirmation = PairingConfirmationRequest(
                        url = "https://host.ts.net:8444",
                        name = "host",
                        cwd = "/tmp",
                        token = null,
                    ),
                ),
            ),
        )
        assertTrue(
            hasBlockingUiStateOverlay(
                RedstartUiState(
                    pendingHumanOps = listOf(
                        PendingHumanOpUi(
                            id = "op-1",
                            kind = "homelab_op",
                            title = "Restart service",
                            prompt = "Approve restart?",
                            op = "restart_service",
                            target = "redstart-server",
                            commandPreview = "systemctl --user restart redstart-server",
                            reason = "test",
                            hostName = "host",
                            createdAt = 1L,
                            expiresAt = 100L,
                        ),
                    ),
                ),
            ),
        )
    }

    @Test
    fun emptySyncedPrefsStillNotifiesHostSyncAndEmptyTtsVoiceClearsSelection() {
        val context = ApplicationProvider.getApplicationContext<Context>()
        val prefs = context.getSharedPreferences("feature_nudges_sync_test", Context.MODE_PRIVATE)
        prefs.edit().clear().putString("tts_voice_name", "en-us-x-sfg").commit()

        FeatureNudgeStore.resetHostPrefsSync()
        assertFalse(FeatureNudgeStore.hostSyncState.value.synced)

        val stateFlow = MutableStateFlow(
            RedstartUiState(url = "wss://host-a.ts.net", selectedVoiceName = "en-us-x-sfg"),
        )
        var ttsCallbackVoice: String? = "unset"
        FleetMergeHelpers.applySyncedPrefsToState(
            prefs = emptyMap(),
            state = stateFlow,
            store = prefs,
            onTtsConfigChanged = { v, _ -> ttsCallbackVoice = v },
        )
        assertTrue(FeatureNudgeStore.hostSyncState.value.synced)
        assertEquals("wss://host-a.ts.net", FeatureNudgeStore.hostSyncState.value.hostUrl)
        assertEquals("unset", ttsCallbackVoice)

        FleetMergeHelpers.applySyncedPrefsToState(
            prefs = mapOf("tts_voice" to ""),
            state = stateFlow,
            store = prefs,
            onTtsConfigChanged = { v, _ -> ttsCallbackVoice = v },
        )
        assertNull(stateFlow.value.selectedVoiceName)
        assertNull(prefs.getString("tts_voice_name", null))
        assertNull(ttsCallbackVoice)
    }

    @Test
    fun coachMarkHostSurfacesNextTipAfterCooldownWhileIdleWithoutParentRecomposition() {
        val registry = NudgeAnchorRegistry()
        registry.update(NudgeId.HANDS_FREE_MODE, Rect(260f, 520f, 316f, 576f))
        val dismissedAt = System.currentTimeMillis()
        val staleCtx = baseEvalContext(
            availableAnchors = setOf(NudgeId.HANDS_FREE_MODE),
            nowMs = dismissedAt + 5L,
        )

        composeRule.mainClock.autoAdvance = false
        composeRule.setContent {
            RedstartTheme {
                Box(modifier = Modifier.size(360.dp, 640.dp)) {
                    FeatureNudgeCoachMarkHost(
                        prefs = NudgePrefsSnapshot(enabled = true, syncedFromHost = true),
                        evalContext = staleCtx,
                        anchorRegistry = registry,
                        lastDismissedAtMs = dismissedAt,
                        onDismiss = {},
                        onDisableTips = {},
                    )
                }
            }
        }

        // Still inside 25s cooldown -> tip must not display.
        composeRule.mainClock.advanceTimeBy(1_000L)
        composeRule.waitForIdle()
        composeRule.onNodeWithText("Swipe up for Hands-Free Mode").assertDoesNotExist()

        // Advance past 25s cooldown + 350ms settle delay -> tip surfaces without parent recomposition.
        composeRule.mainClock.advanceTimeBy(NUDGE_DISMISS_COOLDOWN_MS + 600L)
        composeRule.waitForIdle()
        composeRule.onNodeWithText("Swipe up for Hands-Free Mode").assertIsDisplayed()
    }

    @Test
    fun coachMarkHostSuppressesOffscreenAnchors() {
        val registry = NudgeAnchorRegistry()
        registry.update(NudgeId.DIAGRAM_EXPORT, Rect(40f, 920f, 300f, 980f))

        composeRule.mainClock.autoAdvance = false
        composeRule.setContent {
            RedstartTheme {
                Box(modifier = Modifier.size(360.dp, 640.dp)) {
                    FeatureNudgeCoachMarkHost(
                        prefs = NudgePrefsSnapshot(enabled = true, syncedFromHost = true),
                        evalContext = baseEvalContext(
                            hasDiagramItem = true,
                            availableAnchors = setOf(NudgeId.DIAGRAM_EXPORT),
                        ),
                        anchorRegistry = registry,
                        lastDismissedAtMs = 0L,
                        onDismiss = {},
                        onDisableTips = {},
                    )
                }
            }
        }

        composeRule.mainClock.advanceTimeBy(500L)
        composeRule.waitForIdle()
        composeRule.onNodeWithText("Export diagrams in multiple formats").assertDoesNotExist()
    }

    @Test
    fun syncedPrefsParityAppliesBusySendModePttRawAudioAndPushesPatches() {
        val context = ApplicationProvider.getApplicationContext<Context>()
        val store = context.getSharedPreferences("feature_nudges_parity_test", Context.MODE_PRIVATE)
        store.edit().clear().commit()
        val state = MutableStateFlow(RedstartUiState(url = "wss://workstation.ts.net/ws", token = "tok"))
        var syncedMode: BusySendMode? = null

        FleetMergeHelpers.applySyncedPrefsToState(
            prefs = mapOf(
                "busy_send_mode" to "interrupt",
                "ptt_raw_audio" to "true",
                "tips_enabled" to "true",
            ),
            state = state,
            store = store,
            onTtsConfigChanged = { _, _ -> },
            onBusySendModeSynced = { syncedMode = it },
        )

        assertEquals(BusySendMode.INTERRUPT, state.value.busySendMode)
        assertEquals(BusySendMode.INTERRUPT, syncedMode)
        assertTrue(state.value.rawAudioPromptsEnabled)
        assertEquals("interrupt", store.getString("busy_send_mode", null))
        assertTrue(store.getBoolean("raw_audio_prompts", false))

        val pushed = mutableListOf<Map<String, String>>()
        val scope = CoroutineScope(SupervisorJob() + Dispatchers.Unconfined)
        try {
            FleetMergeHelpers.pushSyncedPrefAsync(
                scope = scope,
                state = state,
                key = "ptt_raw_audio",
                value = "false",
                dispatcher = Dispatchers.Unconfined,
            ) { _, _, patch ->
                pushed.add(patch)
                true
            }
            assertEquals(listOf(mapOf("ptt_raw_audio" to "false")), pushed)
        } finally {
            scope.cancel()
        }
    }
}
