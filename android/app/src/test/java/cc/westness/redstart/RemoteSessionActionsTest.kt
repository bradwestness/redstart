package cc.westness.redstart

import androidx.compose.ui.test.assertCountEquals
import androidx.compose.ui.test.assertIsDisplayed
import androidx.compose.ui.test.junit4.createComposeRule
import androidx.compose.ui.test.onAllNodesWithContentDescription
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performClick
import cc.westness.redstart.ui.theme.RedstartTheme
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.async
import kotlinx.coroutines.runBlocking
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import uniffi.redstart_core.SessionInfo

@RunWith(RobolectricTestRunner::class)
class RemoteSessionActionsTest {
    @get:Rule
    @Suppress("DEPRECATION")
    val composeRule = createComposeRule()

    private val localSession = UnifiedSessionUi(
        hostId = "self",
        hostName = "bazzite",
        hostWebUrl = "",
        hostWsUrl = "ws://127.0.0.1:9123/ws",
        isSelf = true,
        agentId = "agy",
        agentLabel = "Antigravity",
        sessionId = "s-local",
        title = "Local Session",
        cwd = "/repo/redstart",
        updatedAt = 1_700_000_200L,
        pinned = false,
        archived = false,
        activeTurnLabel = null,
        liveState = "live_local",
    )

    private val remoteSession = UnifiedSessionUi(
        hostId = "peer-win",
        hostName = "ML-J1QVPM2FW9",
        hostWebUrl = "https://win.ts.net",
        hostWsUrl = "wss://win.ts.net/ws",
        isSelf = false,
        agentId = "omp",
        agentLabel = "Oh My Pi",
        sessionId = "s-remote",
        title = "CREDIT: Merge PR #88 and refactor RedstartViewModel into smaller pieces with a very long title",
        cwd = "/repo/redstart",
        updatedAt = 1_700_000_100L,
        pinned = false,
        archived = false,
        activeTurnLabel = null,
        liveState = "live_local",
    )

    @Test
    fun unifiedSessionListShowsOverflowMenuForRemoteRowsWithLongTitles() {
        var openedItem: UnifiedSessionUi? = null
        composeRule.setContent {
            RedstartTheme {
                UnifiedSessionList(
                    sessions = listOf(localSession, remoteSession),
                    filters = UnifiedFilterState(tab = UnifiedFilterTab.RECENT),
                    selfHostId = "self",
                    hostErrors = emptyList(),
                    activeSessionId = "s-local",
                    activeAgentId = "agy",
                    showHostTag = true,
                    showAgentTag = true,
                    searchQuery = "",
                    searchSnippets = emptyMap(),
                    knownSessions = listOf(localSession, remoteSession),
                    fleetState = FleetUiState(),
                    worktrees = emptyList(),
                    onSelect = {},
                    onOpenLocalActions = { openedItem = it },
                    onCleanupWorktree = { _, _ -> },
                    onJumpRemoteHit = {},
                )
            }
        }

        val overflowButtons = composeRule.onAllNodesWithContentDescription("Session actions")
        overflowButtons.assertCountEquals(2)
        overflowButtons[1].assertIsDisplayed().performClick()
        assertEquals("s-remote", openedItem?.sessionId)
        assertEquals("peer-win", openedItem?.hostId)
    }

    @Test
    fun sessionActionsContentShowsHostHeaderOpenAndPinArchiveForRemoteSession() {
        var openedOnHost = false
        var pinnedToggled = false
        var archivedToggled = false
        composeRule.setContent {
            RedstartTheme {
                SessionActionsContent(
                    session = SessionInfo(
                        id = remoteSession.sessionId,
                        title = remoteSession.title,
                        cwd = remoteSession.cwd,
                    ),
                    isPinned = false,
                    isArchived = false,
                    canFork = false,
                    canClose = false,
                    onTogglePin = { pinnedToggled = true },
                    onToggleArchive = { archivedToggled = true },
                    onFork = {},
                    onClose = {},
                    hostLabel = remoteSession.hostName,
                    onOpenOnHost = { openedOnHost = true },
                )
            }
        }

        composeRule.onNodeWithText("ML-J1QVPM2FW9 · /repo/redstart").assertIsDisplayed()
        composeRule.onNodeWithText("Open on ML-J1QVPM2FW9").assertIsDisplayed().performClick()
        composeRule.onNodeWithText("Pin to top").assertIsDisplayed().performClick()
        composeRule.onNodeWithText("Archive session").assertIsDisplayed().performClick()
        assertTrue(openedOnHost)
        assertTrue(pinnedToggled)
        assertTrue(archivedToggled)
    }

    @Test
    fun patchSnapshotSessionMetaUpdatesOnlyMatchingRemoteSessionAndGuardsLocalOnlyBuilders() {
        val snap = FleetSessionsSnapshotUi(
            selfHostId = "self",
            selfHostName = "bazzite",
            hasMultipleHosts = true,
            hosts = emptyList(),
            agents = emptyList(),
            sessions = listOf(localSession, remoteSession),
            errors = emptyList(),
        )
        val patched = UnifiedMenuApi.patchSnapshotSessionMeta(
            snapshot = snap,
            hostId = "peer-win",
            sessionId = "s-remote",
            pinned = true,
            archived = null,
        )
        assertFalse(patched.sessions[0].pinned)
        assertTrue(patched.sessions[1].pinned)
        assertFalse(patched.sessions[1].archived)

        val state = RedstartUiState(isConnected = true, cwd = "/repo/redstart")
        val target = SessionInfo(id = remoteSession.sessionId, title = remoteSession.title, cwd = remoteSession.cwd)
        assertNull(buildSessionTeleportAction(target, state, remoteSession, {}, {}))
        assertNull(buildSessionHandoffAction(target, state, remoteSession, {}, {}))
    }

    @Test
    fun parseRemoteSessionMetaResultKeepsUntouchedOmittedFieldsNull() {
        val partial = JSONObject().put("pinned", true)
        val (pin, arch) = UnifiedMenuApi.parseRemoteSessionMetaResult(
            obj = partial,
            requestedPinned = true,
            requestedArchived = null,
        )
        assertEquals(true, pin)
        assertNull(arch)

        val archivedRemote = remoteSession.copy(archived = true)
        val snap = FleetSessionsSnapshotUi(
            selfHostId = "self",
            selfHostName = "bazzite",
            hasMultipleHosts = true,
            hosts = emptyList(),
            agents = emptyList(),
            sessions = listOf(archivedRemote),
            errors = emptyList(),
        )
        val patched = UnifiedMenuApi.patchSnapshotSessionMeta(snap, "peer-win", "s-remote", pin, arch)
        assertTrue(patched.sessions[0].pinned)
        assertTrue(patched.sessions[0].archived)
    }

    @Test
    fun remoteSessionMetaCoordinatorSerializesPinThenArchiveWithoutClobbering() = runBlocking {
        var snapshot = FleetSessionsSnapshotUi(
            selfHostId = "self",
            selfHostName = "bazzite",
            hasMultipleHosts = true,
            hosts = emptyList(),
            agents = emptyList(),
            sessions = listOf(localSession, remoteSession),
            errors = emptyList(),
        )
        val started = mutableListOf<Pair<Boolean?, Boolean?>>()
        val firstStarted = CompletableDeferred<Unit>()
        val firstGate = CompletableDeferred<Result<Pair<Boolean?, Boolean?>>>()
        val secondStarted = CompletableDeferred<Unit>()
        val secondGate = CompletableDeferred<Result<Pair<Boolean?, Boolean?>>>()
        var refreshCount = 0

        val coordinator = RemoteSessionMetaCoordinator { _, _, _, _, pin, arch ->
            val idx = started.size
            started.add(pin to arch)
            if (idx == 0) {
                firstStarted.complete(Unit)
                firstGate.await()
            } else {
                secondStarted.complete(Unit)
                secondGate.await()
            }
        }

        val readCurrent = {
            snapshot.sessions.first { !it.isSelf && it.sessionId == "s-remote" }.let { it.pinned to it.archived }
        }
        val patch: (String, String, Boolean?, Boolean?) -> Unit = { h, s, p, a ->
            snapshot = UnifiedMenuApi.patchSnapshotSessionMeta(snapshot, h, s, p, a)
        }

        val job1 = coordinator.dispatch(
            scope = this,
            request = RemoteSessionMetaDispatch("ws://127.0.0.1:9123/ws", null, "peer-win", "s-remote", pinned = true),
            readCurrent = readCurrent,
            onPatchSnapshot = patch,
            onRefresh = { refreshCount += 1 },
            onFailure = {},
        )!!
        firstStarted.await()
        assertEquals(listOf(true to null), started)
        assertTrue(snapshot.sessions[1].pinned)
        assertFalse(snapshot.sessions[1].archived)

        // Dispatch Archive while Pin is still in flight: must queue behind Pin, not run concurrently.
        val job2 = coordinator.dispatch(
            scope = this,
            request = RemoteSessionMetaDispatch("ws://127.0.0.1:9123/ws", null, "peer-win", "s-remote", archived = true),
            readCurrent = readCurrent,
            onPatchSnapshot = patch,
            onRefresh = { refreshCount += 1 },
            onFailure = {},
        )!!
        assertEquals(1, started.size)
        assertTrue(snapshot.sessions[1].pinned)
        assertTrue(snapshot.sessions[1].archived)

        // Complete Pin with archived=false: must NOT overwrite queued archived=true or refresh early.
        firstGate.complete(Result.success(true to false))
        job1.join()
        assertTrue(snapshot.sessions[1].pinned)
        assertTrue(snapshot.sessions[1].archived)
        assertEquals(0, refreshCount)

        // Archive now executes strictly after Pin committed.
        secondStarted.await()
        assertEquals(listOf(true to null, null to true), started)
        secondGate.complete(Result.success(true to true))
        job2.join()
        assertTrue(snapshot.sessions[1].pinned)
        assertTrue(snapshot.sessions[1].archived)
        assertEquals(1, refreshCount)
    }

    @Test
    fun remoteSessionMetaCoordinatorRollsBackOnFailureAndDropsPostResetCompletions() = runBlocking {
        var snapshot = FleetSessionsSnapshotUi(
            selfHostId = "self",
            selfHostName = "bazzite",
            hasMultipleHosts = true,
            hosts = emptyList(),
            agents = emptyList(),
            sessions = listOf(remoteSession),
            errors = emptyList(),
        )
        val failGate = CompletableDeferred<Result<Pair<Boolean?, Boolean?>>>()
        val resetStarted = CompletableDeferred<Unit>()
        val resetGate = CompletableDeferred<Result<Pair<Boolean?, Boolean?>>>()
        var callIndex = 0
        var failureCount = 0
        var refreshCount = 0

        val coordinator = RemoteSessionMetaCoordinator { _, _, _, _, _, _ ->
            if (callIndex++ == 0) {
                failGate.await()
            } else {
                resetStarted.complete(Unit)
                resetGate.await()
            }
        }
        val readCurrent = {
            snapshot.sessions.first().let { it.pinned to it.archived }
        }
        val patch: (String, String, Boolean?, Boolean?) -> Unit = { h, s, p, a ->
            snapshot = UnifiedMenuApi.patchSnapshotSessionMeta(snapshot, h, s, p, a)
        }

        // 1. Failure rolls back optimistic patch.
        val failJob = coordinator.dispatch(
            scope = this,
            request = RemoteSessionMetaDispatch("ws://127.0.0.1:9123/ws", null, "peer-win", "s-remote", archived = true),
            readCurrent = readCurrent,
            onPatchSnapshot = patch,
            onRefresh = { refreshCount += 1 },
            onFailure = { failureCount += 1 },
        )!!
        assertTrue(snapshot.sessions[0].archived)
        failGate.complete(Result.failure(IllegalStateException("HTTP 502")))
        failJob.join()
        assertFalse(snapshot.sessions[0].archived)
        assertEquals(1, failureCount)
        assertEquals(1, refreshCount)

        // 2. Host switch reset drops late in-flight completions cleanly.
        val staleJob = coordinator.dispatch(
            scope = this,
            request = RemoteSessionMetaDispatch("ws://127.0.0.1:9123/ws", null, "peer-win", "s-remote", pinned = true),
            readCurrent = readCurrent,
            onPatchSnapshot = patch,
            onRefresh = { refreshCount += 1 },
            onFailure = { failureCount += 1 },
        )!!
        resetStarted.await()
        coordinator.reset()
        snapshot = snapshot.copy(sessions = listOf(remoteSession.copy(pinned = false)))
        resetGate.complete(Result.success(true to false))
        staleJob.join()
        assertFalse(snapshot.sessions[0].pinned)
        assertEquals(1, refreshCount)
        assertEquals(1, failureCount)
    }

    @Test
    fun inFlightAndConcurrentFleetFetchesDoNotClobberPendingRemotePatches() = runBlocking {
        val remote1 = remoteSession.copy(sessionId = "s-remote-1", pinned = false, archived = false)
        val remote2 = remoteSession.copy(sessionId = "s-remote-2", pinned = false, archived = false)
        fun makeSnap(r1Pin: Boolean = false, r2Arch: Boolean = false) = FleetSessionsSnapshotUi(
            selfHostId = "self",
            selfHostName = "bazzite",
            hasMultipleHosts = true,
            hosts = emptyList(),
            agents = emptyList(),
            sessions = listOf(localSession, remote1.copy(pinned = r1Pin), remote2.copy(archived = r2Arch)),
            errors = emptyList(),
        )

        val postGates = listOf(
            CompletableDeferred<Result<Pair<Boolean?, Boolean?>>>(),
            CompletableDeferred<Result<Pair<Boolean?, Boolean?>>>(),
        )
        var postIdx = 0
        val coordinator = RemoteSessionMetaCoordinator { _, _, _, _, _, _ ->
            postGates[postIdx++].await()
        }
        val modals = RedstartModalState(UnifiedFilterTab.RECENT, coordinator)
        modals.unifiedSnapshot = makeSnap()

        // 1. Pre-mutation GET started before dispatch must be dropped after dispatch invalidates it.
        val staleGetStarted = CompletableDeferred<Unit>()
        val staleGetGate = CompletableDeferred<FleetSessionsSnapshotUi?>()
        val staleFetchJob = async {
            modals.refreshUnifiedSnapshot("ws://127.0.0.1:9123/ws", null) { _, _, _ ->
                staleGetStarted.complete(Unit)
                staleGetGate.await()
            }
        }
        staleGetStarted.await()

        val job1 = coordinator.dispatch(
            scope = this,
            request = RemoteSessionMetaDispatch("ws://127.0.0.1:9123/ws", null, "peer-win", "s-remote-1", pinned = true),
            readCurrent = { modals.findRemoteSessionMeta("peer-win", "s-remote-1") },
            onPatchSnapshot = { h, s, p, a -> modals.patchUnifiedSessionMeta(h, s, p, a) },
            onRefresh = { modals.unifiedRefreshTick += 1 },
            onFailure = {},
            onInvalidatePendingRefresh = { modals.invalidatePendingUnifiedRefresh() },
        )!!
        val job2 = coordinator.dispatch(
            scope = this,
            request = RemoteSessionMetaDispatch("ws://127.0.0.1:9123/ws", null, "peer-win", "s-remote-2", archived = true),
            readCurrent = { modals.findRemoteSessionMeta("peer-win", "s-remote-2") },
            onPatchSnapshot = { h, s, p, a -> modals.patchUnifiedSessionMeta(h, s, p, a) },
            onRefresh = { modals.unifiedRefreshTick += 1 },
            onFailure = {},
            onInvalidatePendingRefresh = { modals.invalidatePendingUnifiedRefresh() },
        )!!

        // Pre-mutation GET resolves with stale flags: must be dropped by fetchGen check.
        staleGetGate.complete(makeSnap(r1Pin = false, r2Arch = false))
        staleFetchJob.await()
        assertTrue(modals.unifiedSnapshot!!.sessions[1].pinned)
        assertTrue(modals.unifiedSnapshot!!.sessions[2].archived)

        // 2. Concurrent GET started AFTER dispatch overlays pending overrides for both remote keys.
        modals.refreshUnifiedSnapshot("ws://127.0.0.1:9123/ws", null) { _, _, _ ->
            makeSnap(r1Pin = false, r2Arch = false)
        }
        assertTrue(modals.unifiedSnapshot!!.sessions[1].pinned)
        assertTrue(modals.unifiedSnapshot!!.sessions[2].archived)

        // 3. Completing remote-1 while remote-2 is still pending must not trigger an early refresh.
        postGates[0].complete(Result.success(true to false))
        job1.join()
        assertEquals(0, modals.unifiedRefreshTick)
        assertTrue(modals.unifiedSnapshot!!.sessions[2].archived)

        // Completing remote-2 empties all pending keys and triggers the final refresh tick.
        postGates[1].complete(Result.success(false to true))
        job2.join()
        assertEquals(1, modals.unifiedRefreshTick)

        // 4. Host switch reset drops an in-flight GET from the old host.
        val hostGetStarted = CompletableDeferred<Unit>()
        val hostGetGate = CompletableDeferred<FleetSessionsSnapshotUi?>()
        val hostFetchJob = async {
            modals.refreshUnifiedSnapshot("ws://127.0.0.1:9123/ws", null) { _, _, _ ->
                hostGetStarted.complete(Unit)
                hostGetGate.await()
            }
        }
        hostGetStarted.await()
        modals.resetForHostSwitch(UnifiedFilterTab.RECENT)
        hostGetGate.complete(makeSnap())
        hostFetchJob.await()
        assertNull(modals.unifiedSnapshot)
    }

    @Test
    fun queuedSameFieldRollbackRestoresLastServerConfirmedState() = runBlocking {
        var snapshot = FleetSessionsSnapshotUi(
            selfHostId = "self",
            selfHostName = "bazzite",
            hasMultipleHosts = true,
            hosts = emptyList(),
            agents = emptyList(),
            sessions = listOf(remoteSession.copy(pinned = false, archived = false)),
            errors = emptyList(),
        )
        val gates = List(5) { CompletableDeferred<Result<Pair<Boolean?, Boolean?>>>() }
        var idx = 0
        val coordinator = RemoteSessionMetaCoordinator { _, _, _, _, _, _ -> gates[idx++].await() }
        val readCurrent = { snapshot.sessions.first().let { it.pinned to it.archived } }
        val patch: (String, String, Boolean?, Boolean?) -> Unit = { h, s, p, a ->
            snapshot = UnifiedMenuApi.patchSnapshotSessionMeta(snapshot, h, s, p, a)
        }

        // Case A: start false -> M1(true) fails, M2(false) fails -> must roll back to confirmed false.
        val m1 = coordinator.dispatch(
            scope = this,
            request = RemoteSessionMetaDispatch("ws://127.0.0.1:9123/ws", null, "peer-win", "s-remote", pinned = true),
            readCurrent = readCurrent,
            onPatchSnapshot = patch,
            onRefresh = {},
            onFailure = {},
        )!!
        val m2 = coordinator.dispatch(
            scope = this,
            request = RemoteSessionMetaDispatch("ws://127.0.0.1:9123/ws", null, "peer-win", "s-remote", pinned = false),
            readCurrent = readCurrent,
            onPatchSnapshot = patch,
            onRefresh = {},
            onFailure = {},
        )!!
        gates[0].complete(Result.failure(IllegalStateException("HTTP 502")))
        m1.join()
        gates[1].complete(Result.failure(IllegalStateException("HTTP 502")))
        m2.join()
        assertFalse(snapshot.sessions.first().pinned)

        // Case B: start false -> M3(true) succeeds, M4(false) fails, M5(true) fails -> confirmed true.
        val m3 = coordinator.dispatch(
            scope = this,
            request = RemoteSessionMetaDispatch("ws://127.0.0.1:9123/ws", null, "peer-win", "s-remote", pinned = true),
            readCurrent = readCurrent,
            onPatchSnapshot = patch,
            onRefresh = {},
            onFailure = {},
        )!!
        val m4 = coordinator.dispatch(
            scope = this,
            request = RemoteSessionMetaDispatch("ws://127.0.0.1:9123/ws", null, "peer-win", "s-remote", pinned = false),
            readCurrent = readCurrent,
            onPatchSnapshot = patch,
            onRefresh = {},
            onFailure = {},
        )!!
        val m5 = coordinator.dispatch(
            scope = this,
            request = RemoteSessionMetaDispatch("ws://127.0.0.1:9123/ws", null, "peer-win", "s-remote", pinned = true),
            readCurrent = readCurrent,
            onPatchSnapshot = patch,
            onRefresh = {},
            onFailure = {},
        )!!
        gates[2].complete(Result.success(true to false))
        m3.join()
        gates[3].complete(Result.failure(IllegalStateException("HTTP 502")))
        m4.join()
        gates[4].complete(Result.failure(IllegalStateException("HTTP 502")))
        m5.join()
        assertTrue(snapshot.sessions.first().pinned)
    }
}
