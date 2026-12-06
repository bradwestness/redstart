package cc.westness.redstart

import android.app.Application
import androidx.test.core.app.ApplicationProvider
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertSame
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import uniffi.redstart_core.ConfigOptionChoice
import uniffi.redstart_core.ConfigOptionInfo
import uniffi.redstart_core.PlanStep
import uniffi.redstart_core.SessionInfo
import uniffi.redstart_core.SlashCommandInfo
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicLong

@RunWith(RobolectricTestRunner::class)
class AndroidRound4RegressionTest {

    @Test
    fun turnActionBridgePreventsFinishingActivityAndViewModelFromClobberingNewerInstance() {
        TurnActionBridge.resetForTest(defaultForeground = false)
        try {
            val act1 = Any()
            val act2 = Any()
            val vm1 = Any()
            val vm2 = Any()
            val vm1Cancelled = AtomicBoolean(false)
            val vm2Cancelled = AtomicBoolean(false)

            TurnActionBridge.registerHandlers(vm1, onCancelTurn = { vm1Cancelled.set(true) }) { _, _ -> }
            TurnActionBridge.onActivityStarted(act1)
            assertTrue(TurnActionBridge.isAppInForeground)

            // Cross-activity relaunch: act2/vm2 start before act1/vm1 finish
            TurnActionBridge.registerHandlers(vm2, onCancelTurn = { vm2Cancelled.set(true) }) { _, _ -> }
            TurnActionBridge.onActivityStarted(act2)
            assertTrue(TurnActionBridge.isAppInForeground)

            // Finishing act1 stops and vm1 clears -> must NOT clobber act2 foreground or vm2 handlers
            assertFalse(TurnActionBridge.onActivityStopped(act1, changingConfigurations = false))
            assertTrue(TurnActionBridge.isAppInForeground)
            assertFalse(TurnActionBridge.unregisterHandlers(vm1))

            TurnActionBridge.onCancelTurn?.invoke()
            assertFalse(vm1Cancelled.get())
            assertTrue(vm2Cancelled.get())

            // Configuration change keeps app in foreground and removes old token cleanly
            val act3 = Any()
            assertFalse(TurnActionBridge.onActivityStopped(act2, changingConfigurations = true))
            assertTrue(TurnActionBridge.isAppInForeground)
            TurnActionBridge.onActivityStarted(act3)
            assertTrue(TurnActionBridge.onActivityStopped(act3, changingConfigurations = false))
            assertFalse(TurnActionBridge.isAppInForeground)
            assertTrue(TurnActionBridge.unregisterHandlers(vm2))
            assertNull(TurnActionBridge.onCancelTurn)
        } finally {
            TurnActionBridge.resetForTest(defaultForeground = true)
        }
    }

    @Test
    fun epochClientHolderBlocksStaleEpochFromStealingNewerClientOnDisconnect() {
        val holder = EpochClientHolder<String>()
        val epoch = AtomicLong(1L)

        assertTrue(holder.installIfCurrent(1L, epoch::get, "client-epoch-1"))
        assertEquals("client-epoch-1", holder.current)

        // Epoch advances to 2 and installs a new client
        epoch.set(2L)
        assertTrue(holder.installIfCurrent(2L, epoch::get, "client-epoch-2"))

        // Stale epoch 1 attempting takeForDisconnectIfCurrent must NOT steal client-epoch-2
        assertNull(holder.takeForDisconnectIfCurrent(1L, epoch::get))
        assertEquals("client-epoch-2", holder.current)

        // Current epoch 2 CAN take its client cleanly
        assertEquals("client-epoch-2", holder.takeForDisconnectIfCurrent(2L, epoch::get))
        assertNull(holder.current)

        // Cleared holder refuses further installs and takes
        assertTrue(holder.installIfCurrent(2L, epoch::get, "client-epoch-2b"))
        assertEquals("client-epoch-2b", holder.markCleared())
        assertFalse(holder.installIfCurrent(2L, epoch::get, "client-after-clear"))
        assertNull(holder.takeForDisconnectIfCurrent(2L, epoch::get))
    }

    @Test
    fun revertElicitationResolutionUnlocksCardAndSurvivesSilentSnapshotRefresh() {
        val el1 = TimelineItem.Elicitation("el-1", "11", "form", "Choose env", resolvedLabel = null)
        val el2 = TimelineItem.Elicitation("el-2", "12", "form", "Other", resolvedLabel = "Submitted")
        val initial = RedstartUiState(
            sessionId = "sess-A",
            items = listOf(el1, el2),
            isGenerating = true,
            activityLabel = "Waiting for input…",
        )

        val optimistic = ElicitationStateReducers.resolveElicitation(initial, "11", "accept")
        assertEquals("Submitted", (optimistic.items[0] as TimelineItem.Elicitation).resolvedLabel)
        assertEquals("Working…", optimistic.activityLabel)

        val reverted = ElicitationStateReducers.revertElicitationResolution(
            current = optimistic,
            requestIdJson = "11",
            errorBanner = "Failed sending response: socket closed",
        )
        assertNull((reverted.items[0] as TimelineItem.Elicitation).resolvedLabel)
        assertEquals("Submitted", (reverted.items[1] as TimelineItem.Elicitation).resolvedLabel)
        assertEquals("Waiting for input…", reverted.activityLabel)
        assertEquals("Failed sending response: socket closed", reverted.bannerMessage)

        val snap = SessionSnapshotUi(
            sessionId = "sess-A",
            loadedFromAgent = true,
            shortCircuited = false,
            replaySeq = 9L,
            items = listOf(
                TimelineItem.Elicitation("el-1", "11", "form", "Choose env", resolvedLabel = null),
                TimelineItem.Elicitation("el-2", "12", "form", "Other", resolvedLabel = null),
            ),
            plan = emptyList(),
            configOptions = emptyList(),
            activeTurn = ActiveTurnUi("agy", "sess-A", "Waiting…", 1L),
        )
        val refreshed = SessionForegroundSync.applySilentSnapshot(reverted, snap, hasLocalPrompt = false)
        assertNull((refreshed.items[0] as TimelineItem.Elicitation).resolvedLabel)
        assertEquals("Submitted", (refreshed.items[1] as TimelineItem.Elicitation).resolvedLabel)
    }

    @Test
    fun applyConnectStartIsolatesHostStateAndAgentIdAndConnectErrorRestoresDraft() {
        val hostAState = RedstartUiState(
            url = "wss://host-a.ts.net/acp/claude",
            cwd = "/repo-a",
            token = "SECRET_A",
            hostName = "Host A",
            activeAgentId = "claude",
            isConnected = true,
            sessionId = "sess-a",
            sessions = listOf(SessionInfo("sess-a", "A", "/repo-a")),
            items = listOf(TimelineItem.Chat("c-1", "Agent", "From Host A")),
            planSteps = listOf(PlanStep("Step A", "in_progress")),
            configOptions = listOf(
                ConfigOptionInfo("mode", "Mode", "mode", "plan", listOf(ConfigOptionChoice("plan", "Plan", null))),
            ),
            slashCommands = listOf(SlashCommandInfo("/review", "Review")),
            availableAgents = listOf(ServerAgentInfo("claude", "Claude", "claude", "/acp/claude", true)),
            queuedPrompts = listOf(QueuedFollowUp(id = "q-1", text = "Queued A", displayLabel = "Queued A")),
            activeTurns = mapOf("sess-a" to ActiveTurnUi("claude", "sess-a", "Working…", 1L)),
            sessionsAwaitingAttention = setOf("sess-a"),
            usedTokens = 500uL,
            maxTokens = 1000uL,
            sessionUsage = SessionUsageUi(usedTokens = 500uL, maxTokens = 1000uL),
        )

        // Switching to Host B with /acp/codex clears all Host A state and infers codex
        val hostBCodex = SessionLifecycleReducers.applyConnectStart(
            current = hostAState,
            trimmedUrl = "wss://host-b.ts.net/acp/codex",
            cwd = "/repo-b",
            token = "TOKEN_B",
            hostName = "Host B",
            isAutoReconnect = false,
            switchingTarget = true,
            switchingHost = true,
        )
        assertFalse(hostBCodex.isConnected)
        assertEquals("codex", hostBCodex.activeAgentId)
        assertNull(hostBCodex.sessionId)
        assertTrue(hostBCodex.sessions.isEmpty())
        assertTrue(hostBCodex.items.isEmpty())
        assertTrue(hostBCodex.planSteps.isEmpty())
        assertTrue(hostBCodex.configOptions.isEmpty())
        assertTrue(hostBCodex.slashCommands.isEmpty())
        assertTrue(hostBCodex.availableAgents.isEmpty())
        assertTrue(hostBCodex.queuedPrompts.isEmpty())
        assertTrue(hostBCodex.activeTurns.isEmpty())
        assertTrue(hostBCodex.sessionsAwaitingAttention.isEmpty())
        assertNull(hostBCodex.usedTokens)
        assertNull(hostBCodex.sessionUsage)

        // Switching to Host B default /acp clears activeAgentId (never leaks Host A's "claude")
        val hostBDefault = SessionLifecycleReducers.applyConnectStart(
            current = hostAState,
            trimmedUrl = "wss://host-b.ts.net/acp",
            cwd = "/repo-b",
            token = null,
            hostName = "Host B",
            isAutoReconnect = false,
            switchingTarget = true,
            switchingHost = true,
        )
        assertNull(hostBDefault.activeAgentId)
        assertFalse(hostBDefault.isConnected)

        // Failed connect restores staged prompt text into empty composerDraft
        val afterErr = SessionLifecycleReducers.applyConnectError(
            current = hostBDefault.copy(composerDraft = ""),
            vpnActive = true,
            missingTailscale = false,
            isAutoReconnect = false,
            errorText = "Connection refused",
            restoredDraftText = "Please run tests",
        )
        assertEquals("Please run tests", afterErr.composerDraft)
    }

    @Test
    fun lanDiscoveryStopsOnConnectAndBackgroundAndOnlyRestartsWhenEditorVisible() {
        val app = ApplicationProvider.getApplicationContext<Application>()
        app.getSharedPreferences("redstart_prefs", android.content.Context.MODE_PRIVATE).edit().clear().commit()
        val vm = RedstartViewModel(app)
        try {
            assertTrue(vm.state.value.showConnectionEditor)

            // Backgrounding always stops LAN discovery
            vm.onAppBackgrounded()
            assertFalse(vm.isLanDiscoveringForTest())

            // Foregrounding while editor is closed after connect must keep discovery stopped
            vm.connect(
                url = "wss://example.ts.net/acp",
                cwd = "/repo",
                token = null,
                hostName = "Example",
                preferredSessionId = null,
                isAutoReconnect = false,
            )
            assertFalse(vm.state.value.showConnectionEditor)
            assertFalse(vm.isLanDiscoveringForTest())

            vm.onAppForegrounded()
            assertFalse(vm.isLanDiscoveringForTest())
        } finally {
            // Ensure clean teardown even if connect coroutine was started
            vm.onAppBackgrounded()
        }
    }

    @Test
    fun resolveElicitationPreservesOtherItemsReferenceSemantics() {
        val keep = TimelineItem.Chat("c-1", "Agent", "Hello")
        val el = TimelineItem.Elicitation("el-1", "\"req-1\"", "form", "Confirm?", resolvedLabel = null)
        val state = RedstartUiState(sessionId = "s1", items = listOf(keep, el), isGenerating = false, activityLabel = null)
        val declined = ElicitationStateReducers.resolveElicitation(state, "\"req-1\"", "decline")
        assertSame(keep, declined.items[0])
        assertNull(declined.activityLabel)

        val reverted = ElicitationStateReducers.revertElicitationResolution(declined, "\"req-1\"", "err")
        assertNull((reverted.items[1] as TimelineItem.Elicitation).resolvedLabel)
        assertEquals("Waiting for input…", reverted.activityLabel)
    }
}
