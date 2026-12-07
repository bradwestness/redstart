package cc.westness.redstart

import android.content.Context
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import kotlinx.coroutines.runBlocking
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.annotation.Config
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicInteger
import java.util.concurrent.atomic.AtomicLong

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class MultiHostRound4RegressionTest {

    @Test
    fun teardownBumpsEpochBeforeCancelAndStaleEpochCannotRearmAutoReconnect() {
        val app = RuntimeEnvironment.getApplication()
        val prefs = app.getSharedPreferences("redstart_prefs", Context.MODE_PRIVATE)
        prefs.edit().clear().commit()
        val hostA = SavedHostProfile(
            id = "host-a",
            name = "Host A",
            baseUrl = "wss://host-a.tail123.ts.net/acp",
            token = "TOK_A",
            defaultCwd = "/srv/a",
        )
        HostProfileStore.saveRegistry(prefs, HostRegistryState(activeHostId = hostA.id, hosts = listOf(hostA)))

        val vm = RedstartViewModel(app)
        try {
            val epochField = RedstartViewModel::class.java.getDeclaredField("connectionEpoch").apply { isAccessible = true }
            val selectGenField = RedstartViewModel::class.java.getDeclaredField("selectSessionGen").apply { isAccessible = true }
            val turnGenField = RedstartViewModel::class.java.getDeclaredField("turnGeneration").apply { isAccessible = true }
            val pendingField = RedstartViewModel::class.java.getDeclaredField("pendingConnectActions").apply { isAccessible = true }
            val reconnectField = RedstartViewModel::class.java.getDeclaredField("reconnectCoordinator").apply { isAccessible = true }
            val scheduleReconnectMethod = RedstartViewModel::class.java.getDeclaredMethod(
                "scheduleAutoReconnect",
                Long::class.javaPrimitiveType,
            ).apply { isAccessible = true }
            val teardownMethod = RedstartViewModel::class.java.getDeclaredMethod(
                "teardownActiveHostEpochLocked",
                String::class.java,
            ).apply { isAccessible = true }

            val epoch = epochField.get(vm) as AtomicLong
            val selectGen = selectGenField.get(vm) as AtomicLong
            val turnGen = turnGenField.get(vm) as AtomicLong
            val pending = pendingField.get(vm) as PendingConnectActionCoordinator
            val reconnect = reconnectField.get(vm) as AutoReconnectCoordinator

            epoch.set(10L)
            val prevSelect = selectGen.get()
            val prevTurn = turnGen.get()
            pending.markConnectStarted(epoch = 10L, clearPending = false)
            pending.deferOrRunIfConnected(
                canRunNow = false,
                action = PendingPostConnectAction.SelectSession("sess-a"),
            )
            assertTrue(pending.isConnectInFlight())

            // Teardown must advance epoch/generations and clear connectInFlight & pending actions synchronously.
            teardownMethod.invoke(vm, "Host switch test")
            assertEquals(11L, epoch.get())
            assertTrue(selectGen.get() > prevSelect)
            assertTrue(turnGen.get() > prevTurn)
            assertFalse("connectInFlight must be cleared synchronously on teardown", pending.isConnectInFlight())
            assertNull(pending.takePendingBeforeSessionOpen(10L))
            assertNull(pending.finishConnectAndDrain(10L))

            // A stale-epoch (10L) Disconnect callback attempting to schedule auto-reconnect must be rejected.
            scheduleReconnectMethod.invoke(vm, 10L)
            assertFalse("Stale epoch must NOT re-arm AutoReconnectCoordinator", reconnect.isScheduled())
        } finally {
            vm.onAppBackgrounded()
        }
    }

    @Test
    fun silentSnapshotGateRejectsStaleTriggerAndRecoversPreDispatchCancel() {
        val directGate = SilentSnapshotGate()
        val staleLaunched = AtomicBoolean(false)
        val staleAccepted = directGate.trigger(isStillCurrent = { false }) {
            staleLaunched.set(true)
            null
        }
        assertFalse("Stale isStillCurrent must reject trigger", staleAccepted)
        assertFalse("Stale trigger must not invoke launchJob", staleLaunched.get())

        // Pre-dispatch cancellation (job cancels without entering its try/finally body) must still
        // release inFlight and fire onStalePending for any coalesced refresh.
        val pendingRerun = CountDownLatch(1)
        val preDispatchJob = kotlinx.coroutines.Job()
        val accepted = directGate.trigger(
            isStillCurrent = { true },
            onStalePending = { pendingRerun.countDown() },
        ) { _ -> preDispatchJob }
        assertTrue(accepted)
        assertFalse(directGate.trigger(isStillCurrent = { true }) { null })
        preDispatchJob.cancel()
        assertTrue(
            "Pre-dispatch cancelled gate job must trigger coalesced onStalePending",
            pendingRerun.await(3, TimeUnit.SECONDS),
        )
    }

    @Test
    fun silentSnapshotRefreshPreservesCoalescedHostBRefreshAcrossEpochSwitch() = runBlocking {
        val ctx = RuntimeEnvironment.getApplication()
        val dbFile = ctx.getDatabasePath("redstart_search.db")
        dbFile.delete()
        val searchIndex = SessionSearchIndex(ctx)
        val scope = CoroutineScope(SupervisorJob() + Dispatchers.IO)

        try {
            val epoch = AtomicLong(1L)
            val state = MutableStateFlow(
                RedstartUiState(
                    activeHostId = "host-a",
                    url = "wss://a.tail123.ts.net/acp",
                    token = "TOK_A",
                    sessionId = "sess-a",
                    isConnected = true,
                    isLoadingSession = false,
                ),
            )
            val gate = SilentSnapshotGate()
            val hostAFetchEntered = CountDownLatch(1)
            val releaseHostAFetch = CountDownLatch(1)
            val hostBFetchDone = CountDownLatch(1)
            val fetchedUrls = mutableListOf<String>()
            val fetchLock = Any()

            val hostASnap = SessionSnapshotUi(
                sessionId = "sess-a",
                loadedFromAgent = false,
                shortCircuited = true,
                replaySeq = 1L,
                items = listOf(TimelineItem.Chat(id = "a1", sender = "Agent", body = "host-a-reply")),
                plan = emptyList(),
                configOptions = emptyList(),
                activeTurn = null,
            )
            val hostBSnap = SessionSnapshotUi(
                sessionId = "sess-b",
                loadedFromAgent = false,
                shortCircuited = true,
                replaySeq = 2L,
                items = listOf(TimelineItem.Chat(id = "b1", sender = "Agent", body = "host-b-reply")),
                plan = emptyList(),
                configOptions = emptyList(),
                activeTurn = null,
            )

            val coordinator = SessionRefreshCoordinator<String>(
                scope = scope,
                state = state,
                clientProvider = { "client" },
                listSessionsFromClient = { emptyList() },
                promptQueueStore = PromptQueueStore(),
                searchIndex = searchIndex,
                silentSnapshotGate = gate,
                callbacks = SessionRefreshCallbacks(
                    currentEpoch = epoch::get,
                    hasActiveLocalPromptFor = { false },
                    onTurnStateSynced = { _, _ -> },
                ),
                api = SessionRefreshApi(
                    fetchSnapshot = { url, _, sid, _ ->
                        synchronized(fetchLock) { fetchedUrls.add("$url#$sid") }
                        if (url.contains("a.tail123.ts.net")) {
                            hostAFetchEntered.countDown()
                            releaseHostAFetch.await(3, TimeUnit.SECONDS)
                            hostASnap
                        } else {
                            try {
                                hostBSnap
                            } finally {
                                hostBFetchDone.countDown()
                            }
                        }
                    },
                ),
            )

            // Start Host A snapshot refresh on epoch 1 and pause it in fetchSnapshot.
            coordinator.refreshCurrentSessionSnapshotSilently(expectedEpoch = 1L)
            assertTrue(hostAFetchEntered.await(3, TimeUnit.SECONDS))

            // Switch to Host B (epoch 2) without resetting the gate first, and trigger Host B's refresh -> coalesced!
            epoch.set(2L)
            state.update {
                it.copy(
                    activeHostId = "host-b",
                    url = "wss://b.tail123.ts.net/acp",
                    token = "TOK_B",
                    sessionId = "sess-b",
                    items = emptyList(),
                )
            }
            coordinator.refreshCurrentSessionSnapshotSilently(expectedEpoch = 2L)

            // Let Host A finish: its stale snapshot must be ignored AND Host B's coalesced refresh MUST run!
            releaseHostAFetch.countDown()
            assertTrue(
                "Host B coalesced silent snapshot refresh must not be dropped when Host A finishes",
                hostBFetchDone.await(3, TimeUnit.SECONDS),
            )
            val deadline = System.nanoTime() + TimeUnit.SECONDS.toNanos(3)
            while (state.value.items.isEmpty() && System.nanoTime() < deadline) {
                Thread.sleep(15)
            }
            assertEquals(1, state.value.items.size)
            assertEquals("host-b-reply", (state.value.items.first() as TimelineItem.Chat).body)

            // 3. Stale Host A refresh after cancelAndReset must never invoke fetchSnapshot or hijack Host B's gate.
            gate.cancelAndReset()
            val countBeforeStale = synchronized(fetchLock) { fetchedUrls.size }
            coordinator.refreshCurrentSessionSnapshotSilently(expectedEpoch = 1L)
            assertEquals(countBeforeStale, synchronized(fetchLock) { fetchedUrls.size })
        } finally {
            scope.cancel()
            searchIndex.close()
            dbFile.delete()
        }
    }

    @Test
    fun preDispatchConnectCancellationRunsFallbackCleanupAndClearsConnectInFlight() = runBlocking {
        val ctx = RuntimeEnvironment.getApplication()
        val dbFile = ctx.getDatabasePath("redstart_search.db")
        dbFile.delete()
        val searchIndex = SessionSearchIndex(ctx)
        val tracker = DetachedCleanupTracker(searchIndex, Dispatchers.IO)
        val pendingActions = PendingConnectActionCoordinator()
        val scope = CoroutineScope(SupervisorJob() + Dispatchers.IO)

        try {
            // 1. Pre-dispatch cancellation of LAZY connectJob still clears FTS host rows, runs cleanup once,
            // and clears connectInFlight.
            searchIndex.indexSessionMessages("sess-a", listOf("You" to "host-a-repoint-secret"), hostId = "host-1")
            assertTrue(searchIndex.search("host-a-repoint-secret", hostId = "host-1").isNotEmpty())

            pendingActions.markConnectStarted(epoch = 3L, clearPending = true)
            assertTrue(pendingActions.isConnectInFlight())

            val cleanupRuns = AtomicInteger(0)
            val bodyEntered = AtomicBoolean(false)
            val guard = ConnectCleanupGuard(hasFallbackWork = true) {
                cleanupRuns.incrementAndGet()
                searchIndex.clearHost("host-1")
            }

            val lazyConnectJob = scope.launch(Dispatchers.IO, start = CoroutineStart.LAZY) {
                bodyEntered.set(true)
                guard.runInlineIfUnclaimed()
            }.also { job ->
                job.invokeOnCompletion {
                    pendingActions.finishConnectWithoutDrain(3L)
                    tracker.dispatchFallback(guard)
                }
            }

            // Cancel BEFORE start(): simulates pre-dispatch cancellation on Dispatchers.IO.
            lazyConnectJob.cancel()
            assertFalse("Pre-dispatch cancelled coroutine must not enter body", bodyEntered.get())
            assertFalse("connectInFlight must not stay stranded after pre-dispatch cancel", pendingActions.isConnectInFlight())

            tracker.joinPending()
            assertEquals("Fallback cleanup must run exactly once", 1, cleanupRuns.get())
            assertTrue(
                "Repointed host FTS rows must be cleared even on pre-dispatch cancellation",
                searchIndex.search("host-a-repoint-secret", hostId = "host-1").isEmpty(),
            )

            // Subsequent inline attempt must be a no-op.
            guard.runInlineIfUnclaimed()
            assertEquals(1, cleanupRuns.get())

            // 2. Normal inline path: fallback on completion must NOT duplicate cleanup.
            val inlineRuns = AtomicInteger(0)
            val inlineGuard = ConnectCleanupGuard(hasFallbackWork = true) {
                inlineRuns.incrementAndGet()
            }
            val normalJob = scope.launch(Dispatchers.IO, start = CoroutineStart.LAZY) {
                inlineGuard.runInlineIfUnclaimed()
            }.also { job ->
                job.invokeOnCompletion { tracker.dispatchFallback(inlineGuard) }
            }
            normalJob.start()
            normalJob.join()
            tracker.joinPending()
            assertEquals("Inline + completion must run cleanup exactly once", 1, inlineRuns.get())
        } finally {
            scope.cancel()
            searchIndex.close()
            dbFile.delete()
        }
    }

    @Test
    fun rapidRepointFollowedByLastHostDeleteClearsFtsAndConnectInFlight() {
        val app = RuntimeEnvironment.getApplication()
        val dbFile = app.getDatabasePath("redstart_search.db")
        dbFile.delete()
        val prefs = app.getSharedPreferences("redstart_prefs", Context.MODE_PRIVATE)
        prefs.edit().clear().commit()
        val hostA = SavedHostProfile(
            id = "host-only",
            name = "OnlyHost",
            baseUrl = "wss://only-a.tail123.ts.net/acp",
            token = "TOK_A",
            defaultCwd = "/srv/a",
        )
        HostProfileStore.saveRegistry(prefs, HostRegistryState(activeHostId = hostA.id, hosts = listOf(hostA)))
        val vm = RedstartViewModel(app)
        try {
            val searchIndexField = RedstartViewModel::class.java.getDeclaredField("searchIndex").apply { isAccessible = true }
            val vmSearchIndex = searchIndexField.get(vm) as SessionSearchIndex
            val pendingField = RedstartViewModel::class.java.getDeclaredField("pendingConnectActions").apply { isAccessible = true }
            val vmPending = pendingField.get(vm) as PendingConnectActionCoordinator

            vmSearchIndex.indexSessionMessages("sess-only", listOf("You" to "rapid-repoint-delete-secret"), hostId = hostA.id)
            assertTrue(vmSearchIndex.search("rapid-repoint-delete-secret", hostId = hostA.id).isNotEmpty())

            assertTrue(
                vm.saveHostProfile(
                    HostEditInput(
                        existingHostId = hostA.id,
                        name = "OnlyHostRepointed",
                        url = "wss://only-b.tail123.ts.net/acp",
                        token = "",
                        defaultCwd = "/srv/b",
                        additionalDirs = "",
                        mcpServersRaw = "",
                    ),
                ),
            )
            // Immediately delete the last host right after saveHostProfile launched LAZY connectJob.
            vm.deleteHostProfile(hostA.id)

            assertFalse(
                "Deleting the last host right after repoint must never strand connectInFlight=true",
                vmPending.isConnectInFlight(),
            )
            val deadline = System.nanoTime() + TimeUnit.SECONDS.toNanos(3)
            while (vmSearchIndex.search("rapid-repoint-delete-secret", hostId = hostA.id).isNotEmpty() && System.nanoTime() < deadline) {
                Thread.sleep(15)
            }
            assertTrue(
                "Host A FTS rows must be cleared even when connectJob is cancelled immediately by deleteHostProfile",
                vmSearchIndex.search("rapid-repoint-delete-secret", hostId = hostA.id).isEmpty(),
            )
        } finally {
            vm.onAppBackgrounded()
            dbFile.delete()
        }
    }
}
