package cc.westness.redstart

import android.app.Application
import android.content.Context
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.runtime.snapshots.Snapshot
import androidx.compose.ui.test.assertIsDisplayed
import androidx.compose.ui.test.junit4.createComposeRule
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performClick
import androidx.test.core.app.ApplicationProvider
import java.util.concurrent.atomic.AtomicInteger
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.runBlocking
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import uniffi.redstart_core.SessionInfo

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class ReconnectPreservationTest {
    @get:Rule
    @Suppress("DEPRECATION")
    val composeRule = createComposeRule()

    @Test
    fun resolveConnectTargetSessionPreservesOpenSessionAcrossPartialPostRestartCatalog() {
        val partialCatalog = listOf(
            SessionInfo(id = "s-other-1", title = "Other", cwd = "/repo/other"),
            SessionInfo(id = "s-remote", title = "Remote", cwd = "/repo/remote"),
        )
        val remoteState = ClientStateUi(
            activeAgentId = "agy",
            activeSessionId = "s-remote",
            activeCwd = "/repo/remote",
            lastSessionsByAgent = mapOf("agy" to "s-remote"),
            busySendMode = null,
        )

        val preserved = HostTargetResolver.resolveConnectTargetSession(
            sessions = partialCatalog,
            remoteState = remoteState,
            currentAgentId = "agy",
            preferredSessionId = "s-open-before-restart",
            explicitSessionTarget = false,
            pendingAction = null,
            fallbackCwd = "/repo/current",
            archivedSessionIds = emptySet(),
            preservePreferredSession = true,
        )
        assertEquals("s-open-before-restart", preserved.targetSession?.id)
        assertEquals("/repo/current", preserved.effectiveCwd)

        // Archived preferred session is still skipped even when preservePreferredSession = true.
        val archivedSkipped = HostTargetResolver.resolveConnectTargetSession(
            sessions = partialCatalog,
            remoteState = remoteState,
            currentAgentId = "agy",
            preferredSessionId = "s-archived",
            explicitSessionTarget = false,
            pendingAction = null,
            fallbackCwd = "/repo/current",
            archivedSessionIds = setOf("s-archived"),
            preservePreferredSession = true,
        )
        assertEquals("s-remote", archivedSkipped.targetSession?.id)
    }

    @Test
    fun stagedPromptReconnectPreservesOpenSessionAcrossPartialPostRestartCatalog() {
        val openState = RedstartUiState(
            url = "wss://workstation.ts.net/ws?agent=agy",
            cwd = "/repo/current",
            token = "tok",
            hostName = "workstation",
            sessionId = "s-open",
        )
        val params = PromptTurnCoordinator.buildStagedPromptReconnectParams(openState)
        assertTrue(params.preserveSession)
        assertEquals("s-open", params.preferredSessionId)

        val noSessionParams = PromptTurnCoordinator.buildStagedPromptReconnectParams(
            openState.copy(sessionId = null),
        )
        assertFalse(noSessionParams.preserveSession)

        val partialCatalog = listOf(SessionInfo(id = "s-other", title = "Other", cwd = "/repo/other"))
        val remoteState = ClientStateUi(
            activeAgentId = "agy",
            activeSessionId = "s-other",
            activeCwd = "/repo/other",
            lastSessionsByAgent = mapOf("agy" to "s-other"),
            busySendMode = null,
        )
        val selection = HostTargetResolver.resolveConnectTargetSession(
            sessions = partialCatalog,
            remoteState = remoteState,
            currentAgentId = "agy",
            preferredSessionId = params.preferredSessionId,
            explicitSessionTarget = params.explicitSessionTarget,
            pendingAction = null,
            fallbackCwd = params.cwd,
            archivedSessionIds = emptySet(),
            preservePreferredSession = params.preserveSession,
        )
        assertEquals("s-open", selection.targetSession?.id)
    }

    @Test
    fun applyConnectionChangedUsesReconnectingWhenAutoReconnectWillRun() {
        val connected = RedstartUiState(
            url = "wss://workstation.ts.net/ws?agent=agy",
            isConnected = true,
            connectionState = "Agy 1.0",
        )
        val autoRetrying = SessionLifecycleReducers.applyConnectionChanged(
            current = connected,
            label = "Disconnected",
            connected = false,
            errMsg = null,
            connectInFlight = false,
            suppressErrorDialog = false,
            willAutoReconnect = true,
        )
        assertEquals("Reconnecting…", autoRetrying.connectionState)
        assertFalse(autoRetrying.isConnected)

        val nonRetryError = SessionLifecycleReducers.applyConnectionChanged(
            current = connected,
            label = "Connection failed",
            connected = false,
            errMsg = "TLS error",
            connectInFlight = false,
            suppressErrorDialog = false,
            willAutoReconnect = false,
        )
        assertEquals("Connection failed", nonRetryError.connectionState)
        assertEquals("TLS error", nonRetryError.errorDialogMessage)
    }

    private fun applyComposeState(block: () -> Unit) {
        composeRule.runOnIdle {
            block()
            Snapshot.sendApplyNotifications()
        }
        composeRule.mainClock.advanceTimeByFrame()
        composeRule.waitForIdle()
    }

    @Test
    fun reconnectBannerUsesMonotonicGraceWindowAndDoesNotFlickerAcrossRetries() {
        assertFalse(isImmediateReconnectFailureStatus("Connecting…"))
        assertFalse(isImmediateReconnectFailureStatus("Reconnecting…"))
        assertFalse(isImmediateReconnectFailureStatus("Disconnected"))
        assertTrue(isImmediateReconnectFailureStatus("Connection failed"))

        val clicks = AtomicInteger(0)
        var visibleCandidate by mutableStateOf(true)
        var connectionState by mutableStateOf("Disconnected")
        composeRule.mainClock.autoAdvance = false
        composeRule.setContent {
            ReconnectStatusBanner(
                visibleCandidate = visibleCandidate,
                connectionState = connectionState,
                onReconnect = { clicks.incrementAndGet() },
                graceMs = 2_500L,
            )
        }

        // Must not flash immediately at t=0s on disconnect before auto-reconnect fires.
        composeRule.waitForIdle()
        composeRule.onNodeWithText("Reconnect").assertDoesNotExist()
        composeRule.onNodeWithText("Continue here").assertDoesNotExist()

        // Attempt 0 starts at t=1.5s ("Reconnecting…") and fails at t=1.6s ("Disconnected"):
        // must remain hidden until the single monotonic 2.5s grace window elapses.
        composeRule.mainClock.advanceTimeBy(1_500L)
        applyComposeState { connectionState = "Reconnecting…" }
        composeRule.onNodeWithText("Reconnect").assertDoesNotExist()

        composeRule.mainClock.advanceTimeBy(100L)
        applyComposeState { connectionState = "Disconnected" }
        composeRule.onNodeWithText("Reconnect").assertDoesNotExist()

        // At t~2.63s (> 2.5s), banner appears monotonically.
        composeRule.mainClock.advanceTimeBy(1_000L)
        composeRule.waitForIdle()
        composeRule.onNodeWithText("Disconnected").assertIsDisplayed()
        composeRule.onNodeWithText("Reconnect").assertIsDisplayed()

        // Subsequent retry cycle ("Reconnecting…" -> "Disconnected") must NOT hide or flicker banner.
        composeRule.mainClock.advanceTimeBy(2_000L)
        applyComposeState { connectionState = "Reconnecting…" }
        composeRule.onNodeWithText("Reconnecting…").assertIsDisplayed()
        composeRule.onNodeWithText("Reconnect").assertIsDisplayed().performClick()
        assertEquals(1, clicks.get())

        applyComposeState { connectionState = "Disconnected" }
        composeRule.onNodeWithText("Disconnected").assertIsDisplayed()
        composeRule.onNodeWithText("Reconnect").assertIsDisplayed()

        // Reconnect succeeds -> hides banner and resets grace timer for future disconnects.
        applyComposeState { visibleCandidate = false }
        composeRule.onNodeWithText("Reconnect").assertDoesNotExist()

        applyComposeState {
            visibleCandidate = true
            connectionState = "Reconnecting…"
        }
        composeRule.onNodeWithText("Reconnect").assertDoesNotExist()
    }

    @Test
    fun connectionFailedBannerShowsImmediatelyAndStaysVisibleDuringManualRetry() {
        val clicks = AtomicInteger(0)
        var connectionState by mutableStateOf("Connection failed")
        composeRule.mainClock.autoAdvance = false
        composeRule.setContent {
            ReconnectStatusBanner(
                visibleCandidate = true,
                connectionState = connectionState,
                onReconnect = { clicks.incrementAndGet() },
                graceMs = 2_500L,
            )
        }
        composeRule.waitForIdle()
        composeRule.onNodeWithText("Connection failed").assertIsDisplayed()
        composeRule.onNodeWithText("Reconnect").assertIsDisplayed().performClick()
        assertEquals(1, clicks.get())

        // Tapping Reconnect transitions to "Connecting…" without flickering the banner away.
        applyComposeState { connectionState = "Connecting…" }
        composeRule.onNodeWithText("Connecting…").assertIsDisplayed()
        composeRule.onNodeWithText("Reconnect").assertIsDisplayed()
    }

    @Test
    fun dispatchPendingPromptAfterConnectClearsAndRestoresDraftOnSessionMismatch() {
        val url = "wss://workstation.ts.net/acp/agy"
        val app = ApplicationProvider.getApplicationContext<Application>()
        app.getSharedPreferences("redstart_prefs", Context.MODE_PRIVATE).edit().clear().commit()
        val vm = RedstartViewModel(app)
        try {
            val rt = vm.rt
            rt.connectionEpoch.set(5L)

            // 1. Original session disappeared after reconnect (fresh session s-2 created) ->
            // pendingPromptAfterConnect is cleared and draft is restored directly into active composer.
            rt.state.update {
                it.copy(
                    activeHostId = "host-1",
                    url = url,
                    sessionId = "s-2",
                    sessions = listOf(SessionInfo(id = "s-2", title = "Fresh", cwd = "/repo")),
                    composerDraft = "",
                )
            }
            rt.pendingPromptAfterConnect = QueuedPrompt("Please summarize logs", null, url, "s-1")
            runBlocking {
                vm.connection.bootstrap.dispatchPendingPromptAfterConnect(5L, url, "s-2")
            }
            assertNull(rt.pendingPromptAfterConnect)
            assertEquals("Please summarize logs", vm.state.value.composerDraft)
            assertTrue(vm.state.value.bannerMessage?.contains("draft restored") == true)

            // 2. Original session s-1 still exists in catalog while reconnect landed on s-2 ->
            // pendingPromptAfterConnect is cleared and draft is saved back to s-1 in draftStore.
            rt.state.update {
                it.copy(
                    activeHostId = "host-1",
                    url = url,
                    sessionId = "s-2",
                    sessions = listOf(
                        SessionInfo(id = "s-1", title = "Original", cwd = "/repo"),
                        SessionInfo(id = "s-2", title = "Other", cwd = "/repo"),
                    ),
                    composerDraft = "",
                    bannerMessage = null,
                )
            }
            rt.pendingPromptAfterConnect = QueuedPrompt("Continue task on s-1", null, url, "s-1")
            runBlocking {
                vm.connection.bootstrap.dispatchPendingPromptAfterConnect(5L, url, "s-2")
            }
            assertNull(rt.pendingPromptAfterConnect)
            assertEquals("", vm.state.value.composerDraft)
            assertEquals("Continue task on s-1", rt.draftStore.get("host-1", "s-1").text)
            assertTrue(vm.state.value.bannerMessage?.contains("original session") == true)

            // 3. Mismatched URL leaves pendingPromptAfterConnect untouched.
            val otherPrompt = QueuedPrompt("Other host prompt", null, "wss://other.ts.net/acp", "s-9")
            rt.pendingPromptAfterConnect = otherPrompt
            runBlocking {
                vm.connection.bootstrap.dispatchPendingPromptAfterConnect(5L, url, "s-2")
            }
            assertEquals(otherPrompt, rt.pendingPromptAfterConnect)
        } finally {
            vm.onAppBackgrounded()
        }
    }

    @Test
    fun clearingDraftAndReplayingSentTurnNeverResurrectsStaleComposerText() {
        assertEquals(6_000L, RECONNECT_BANNER_GRACE_MS)
        assertTrue(DraftRestoreReducers.isMidTurnDisconnectError("WebSocket closed unexpectedly"))
        assertTrue(DraftRestoreReducers.isMidTurnDisconnectError("Connection reset by peer"))
        assertTrue(DraftRestoreReducers.isMidTurnDisconnectError("Broken pipe"))
        assertFalse(DraftRestoreReducers.isMidTurnDisconnectError("Not connected to server"))
        assertFalse(DraftRestoreReducers.isMidTurnDisconnectError("Previous turn is still running"))

        val app = ApplicationProvider.getApplicationContext<Application>()
        app.getSharedPreferences("redstart_prefs", Context.MODE_PRIVATE).edit().clear().commit()
        val vm = RedstartViewModel(app)
        try {
            val rt = vm.rt
            rt.state.update {
                it.copy(
                    activeHostId = "host-1",
                    sessionId = "s-1",
                    composerDraft = "",
                )
            }
            // Simulate switching away/back where draftStore held an older draft, then clearing composer.
            rt.draftStore.mergeDraft("host-1", "s-1", "Old sent prompt")
            vm.updateComposerDraft("Old sent prompt")
            vm.updateComposerDraft("")
            assertEquals("", rt.draftStore.get("host-1", "s-1").text)

            // Reconnecting after clearing must NOT resurrect the cleared text.
            val afterConnect = SessionLifecycleReducers.applyConnectSuccess(
                current = rt.state.value,
                activeSession = "s-1",
                updatedSessions = emptyList(),
                restoredDraft = rt.draftStore.get("host-1", "s-1"),
            )
            assertEquals("", afterConnect.composerDraft)

            // Even if a stale draft somehow lingered in draftStore, if it matches a recent sent user turn
            // in the replayed session timeline, applyConnectSuccess and pruneAlreadySentDraft drop it.
            rt.draftStore.mergeDraft("host-1", "s-1", "Already delivered prompt")
            val replayedItems = listOf(
                TimelineItem.Chat(id = "u-1", sender = "You", body = "Already delivered prompt"),
                TimelineItem.Chat(id = "a-1", sender = "Agent", body = "Done!"),
            )
            val connectedWithHistory = SessionLifecycleReducers.applyConnectSuccess(
                current = rt.state.value.copy(items = replayedItems, composerDraft = ""),
                activeSession = "s-1",
                updatedSessions = emptyList(),
                restoredDraft = rt.draftStore.get("host-1", "s-1"),
            )
            assertEquals("", connectedWithHistory.composerDraft)

            rt.state.update { it.copy(composerDraft = "Already delivered prompt", items = replayedItems) }
            rt.pruneAlreadySentDraft("host-1", "s-1", replayedItems)
            assertEquals("", rt.state.value.composerDraft)
            assertEquals("", rt.draftStore.get("host-1", "s-1").text)

            // Genuine unsent draft that does NOT match sent turns is preserved.
            vm.updateComposerDraft("Brand new follow-up")
            rt.pruneAlreadySentDraft("host-1", "s-1", replayedItems)
            assertEquals("Brand new follow-up", rt.state.value.composerDraft)
            assertEquals("Brand new follow-up", rt.draftStore.get("host-1", "s-1").text)
        } finally {
            vm.onAppBackgrounded()
        }
    }

    @Test
    fun stagingPromptForReconnectDoesNotStickErrorBannerAndClearsOnConnectSuccess() {
        val initial = RedstartUiState(
            url = "wss://workstation.ts.net/acp/agy",
            sessionId = "s-1",
            isConnected = false,
            connectionState = "Reconnecting…",
            composerDraft = "Please run tests",
        )

        val staged = SessionLifecycleReducers.applyStagedPromptForReconnect(initial)
        assertEquals("", staged.composerDraft)
        assertEquals(null, staged.bannerMessage)
        assertEquals(RESUMING_SESSION_STATUS, staged.connectionState)
        assertEquals(RESUMING_SESSION_STATUS, staged.activityLabel)

        // When reconnect completes, the transient resuming activity clears automatically.
        val connected = SessionLifecycleReducers.applyConnectSuccess(
            current = staged,
            activeSession = "s-1",
            updatedSessions = emptyList(),
            restoredDraft = null,
        )
        assertEquals(true, connected.isConnected)
        assertEquals(null, connected.bannerMessage)
        assertEquals(null, connected.activityLabel)

        // Genuine session banners (e.g. fresh session notice) are preserved on connect success.
        val freshNotice = SessionLifecycleReducers.applyConnectSuccess(
            current = staged.withBanner("Started a fresh session here"),
            activeSession = "s-2",
            updatedSessions = emptyList(),
            restoredDraft = null,
        )
        assertEquals("Started a fresh session here", freshNotice.bannerMessage)
        assertEquals(null, freshNotice.activityLabel)
    }
}
