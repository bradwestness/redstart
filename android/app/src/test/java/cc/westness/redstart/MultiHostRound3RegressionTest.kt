package cc.westness.redstart

import android.content.Context
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import kotlinx.coroutines.runBlocking
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.annotation.Config
import uniffi.redstart_core.AuthMethodInfo
import uniffi.redstart_core.ConfigOptionInfo
import uniffi.redstart_core.PromptResourceAttachment
import uniffi.redstart_core.RedstartEvent
import uniffi.redstart_core.SessionInfo
import uniffi.redstart_core.SlashCommandInfo
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicInteger
import java.util.concurrent.atomic.AtomicLong
import java.util.concurrent.atomic.AtomicReference

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class MultiHostRound3RegressionTest {

    @Test
    fun activeHostUrlRepointEvictsDraftWithoutReinsertingAndTearsDownEpochBeforeCommit() {
        val app = RuntimeEnvironment.getApplication()
        val prefs = app.getSharedPreferences("redstart_prefs", Context.MODE_PRIVATE)
        prefs.edit().clear().commit()
        val dbFile = app.getDatabasePath("redstart_search.db")
        dbFile.delete()

        val hostA = SavedHostProfile(
            id = "host-repoint-1",
            serverHostId = "rs-host-a",
            tailnetDnsName = "host-a.tail123.ts.net",
            name = "HostA",
            baseUrl = "wss://host-a.tail123.ts.net/acp",
            token = "TOK_A",
            defaultCwd = "/srv/a",
            lastSessionId = "sess-a",
        )
        val hostB = SavedHostProfile(
            id = "host-other-2",
            name = "HostB",
            baseUrl = "wss://host-other.tail123.ts.net/acp",
            token = "TOK_B",
            defaultCwd = "/srv/b",
            lastSessionId = "sess-b",
        )
        HostProfileStore.saveRegistry(prefs, HostRegistryState(activeHostId = hostA.id, hosts = listOf(hostA, hostB)))

        // 1. Coordinator invokes onActiveTargetRepoint BEFORE committing state/prefs on active URL change,
        // and does NOT invoke it when edit is rejected (duplicate URL).
        val coordScope = CoroutineScope(SupervisorJob() + Dispatchers.Unconfined)
        val coordIndex = SessionSearchIndex(app)
        val coordEpoch = AtomicLong(10L)
        try {
            val coordState = MutableStateFlow(
                RedstartUiState(
                    activeHostId = hostA.id,
                    url = hostA.baseUrl,
                    hostName = hostA.name,
                    savedHosts = listOf(hostA, hostB),
                ),
            )
            val coord = HostManagerCoordinator(prefs, coordScope, coordState, coordIndex, coordEpoch::get)

            var callbackCount = 0
            val rejected = coord.saveHostEditWithResult(
                HostEditInput(
                    existingHostId = hostA.id,
                    name = "Dup",
                    url = hostB.baseUrl,
                    token = "",
                    defaultCwd = ".",
                    additionalDirs = "",
                    mcpServersRaw = "",
                ),
                clearSearchAsync = false,
            ) {
                callbackCount++
            }
            assertNull("Duplicate URL edit must be rejected", rejected)
            assertEquals("Rejected edit must NOT trigger active teardown", 0, callbackCount)

            var sawOldUrlDuringTeardown = false
            val accepted = coord.saveHostEditWithResult(
                HostEditInput(
                    existingHostId = hostA.id,
                    name = "HostC",
                    url = "wss://host-c.tail123.ts.net/acp",
                    token = "",
                    defaultCwd = "/srv/c",
                    additionalDirs = "",
                    mcpServersRaw = "",
                ),
                clearSearchAsync = false,
            ) {
                callbackCount++
                sawOldUrlDuringTeardown =
                    coordState.value.savedHosts.first { it.id == hostA.id }.baseUrl == hostA.baseUrl
                coordEpoch.incrementAndGet()
            }
            assertNotNull(accepted)
            assertTrue(accepted!!.urlChangedTarget)
            assertTrue(accepted.wasActiveHost)
            assertEquals(1, callbackCount)
            assertTrue("Teardown callback must run BEFORE savedHosts is mutated", sawOldUrlDuringTeardown)
        } finally {
            coordScope.cancel()
            coordIndex.close()
        }

        // 2. End-to-end RedstartViewModel.saveHostProfile: repointing the active host MUST NOT
        // re-insert Host A's unsent composer draft/attachments back into draftStore via connectInternal,
        // and MUST clear Host A's FTS rows synchronously in the connect pipeline.
        HostProfileStore.saveRegistry(prefs, HostRegistryState(activeHostId = hostA.id, hosts = listOf(hostA, hostB)))
        val vm = RedstartViewModel(app)
        try {
            val stateField = RedstartViewModel::class.java.getDeclaredField("_state").apply { isAccessible = true }
            @Suppress("UNCHECKED_CAST")
            val vmState = stateField.get(vm) as MutableStateFlow<RedstartUiState>
            val draftStoreField = RedstartViewModel::class.java.getDeclaredField("draftStore").apply { isAccessible = true }
            val draftStore = draftStoreField.get(vm) as SessionDraftStore
            val searchIndexField = RedstartViewModel::class.java.getDeclaredField("searchIndex").apply { isAccessible = true }
            val vmSearchIndex = searchIndexField.get(vm) as SessionSearchIndex
            val epochField = RedstartViewModel::class.java.getDeclaredField("connectionEpoch").apply { isAccessible = true }
            val vmEpoch = epochField.get(vm) as AtomicLong

            val epochBefore = vmEpoch.get()
            vmSearchIndex.indexSessionMessages("sess-a", listOf("You" to "secret-alpha-needle"), hostId = hostA.id)
            assertTrue(vmSearchIndex.search("secret-alpha-needle", hostId = hostA.id).isNotEmpty())

            val attachedImage = PendingImageAttachment(
                id = "img-1",
                mimeType = "image/png",
                dataBase64 = "AQID",
                previewBytes = byteArrayOf(1, 2, 3),
                label = "a.png",
            )
            val attachedRes = PromptResourceAttachment(uri = "file:///srv/a/secret.txt", name = "secret.txt", mimeType = "text/plain", text = null)
            draftStore.mergeText(hostA.id, "sess-a", "stored draft A")
            vmState.update {
                it.copy(
                    activeHostId = hostA.id,
                    url = hostA.baseUrl,
                    sessionId = "sess-a",
                    composerDraft = "unsent Host A secret draft",
                    pendingImages = listOf(attachedImage),
                    pendingResources = listOf(attachedRes),
                    savedHosts = listOf(hostA, hostB),
                )
            }

            val ok = vm.saveHostProfile(
                HostEditInput(
                    existingHostId = hostA.id,
                    name = "RepointedHost",
                    url = "wss://host-new.tail123.ts.net/acp",
                    token = "",
                    defaultCwd = "/srv/new",
                    additionalDirs = "",
                    mcpServersRaw = "",
                ),
            )
            assertTrue(ok)
            assertTrue("Epoch must advance on active host repoint", vmEpoch.get() > epochBefore)

            // Deterministically verify draft was NOT re-inserted under hostA.id / sess-a.
            val reloadedDraft = draftStore.get(hostA.id, "sess-a")
            assertEquals("Evicted draft must not be re-saved by connectInternal", "", reloadedDraft.text)
            assertTrue("Evicted images must not be re-saved by connectInternal", reloadedDraft.images.isEmpty())
            assertTrue("Evicted resources must not be re-saved by connectInternal", reloadedDraft.resources.isEmpty())
            assertEquals("", vm.state.value.composerDraft)
            assertTrue(vm.state.value.pendingImages.isEmpty())
            assertTrue(vm.state.value.pendingResources.isEmpty())

            // Wait for runConnectPipeline to execute clearHost synchronously before connect completes.
            val deadline = System.nanoTime() + TimeUnit.SECONDS.toNanos(3)
            while (vmSearchIndex.search("secret-alpha-needle", hostId = hostA.id).isNotEmpty() && System.nanoTime() < deadline) {
                Thread.sleep(15)
            }
            assertTrue(
                "Host A FTS index rows must be cleared after repoint",
                vmSearchIndex.search("secret-alpha-needle", hostId = hostA.id).isEmpty(),
            )

            // 3. Editing a NON-active host's URL with connectAfter=true MUST preserve active host's draft!
            vmState.update {
                it.copy(
                    activeHostId = hostA.id,
                    url = "wss://host-new.tail123.ts.net/acp",
                    sessionId = "sess-new",
                    composerDraft = "keep active draft",
                )
            }
            draftStore.mergeText(hostB.id, "sess-b", "old hostB draft")
            val okNonActive = vm.saveHostProfile(
                HostEditInput(
                    existingHostId = hostB.id,
                    name = "HostBRepointed",
                    url = "wss://host-b2.tail123.ts.net/acp",
                    token = "",
                    defaultCwd = "/srv/b2",
                    additionalDirs = "",
                    mcpServersRaw = "",
                ),
                connectAfter = true,
            )
            assertTrue(okNonActive)
            assertEquals("Active host draft must be saved when switching to repointed non-active host", "keep active draft", draftStore.get(hostA.id, "sess-new").text)
            assertEquals("Repointed non-active host draft must be evicted", "", draftStore.get(hostB.id, "sess-b").text)
        } finally {
            vm.onAppBackgrounded()
            dbFile.delete()
        }
    }

    @Test
    fun staleConnectCompletionDoesNotDispatchDeferredActionsOrCrossHostRefreshes() = runBlocking {
        val app = RuntimeEnvironment.getApplication()
        app.getSharedPreferences("redstart_prefs", Context.MODE_PRIVATE).edit().clear().commit()
        val vm = RedstartViewModel(app)
        try {
            val stateField = RedstartViewModel::class.java.getDeclaredField("_state").apply { isAccessible = true }
            @Suppress("UNCHECKED_CAST")
            val vmState = stateField.get(vm) as MutableStateFlow<RedstartUiState>
            val epochField = RedstartViewModel::class.java.getDeclaredField("connectionEpoch").apply { isAccessible = true }
            val vmEpoch = epochField.get(vm) as AtomicLong
            val pendingField = RedstartViewModel::class.java.getDeclaredField("pendingConnectActions").apply { isAccessible = true }
            val pendingActions = pendingField.get(vm) as PendingConnectActionCoordinator

            // Host B (epoch 2) is currently connecting with its own deferred action.
            vmEpoch.set(2L)
            pendingActions.markConnectStarted(epoch = 2L, clearPending = true)
            pendingActions.deferOrRunIfConnected(
                canRunNow = false,
                action = PendingPostConnectAction.SelectSession("sess-host-b"),
            )
            vmState.update {
                it.copy(
                    activeHostId = "host-b",
                    url = "wss://b.tail123.ts.net/acp",
                    isConnected = false,
                    sessionId = null,
                    cwd = "/srv/host-b",
                )
            }

            // Stale Host A (epoch 1) tries to dispatch its drained post-connect action.
            vm.connection.dispatchPendingPostConnectAction(
                1L,
                PendingPostConnectAction.StartNewSession("/srv/host-a"),
                "sess-host-a",
            )

            // Host B's pending action must remain untouched!
            val drainedB = pendingActions.takePendingBeforeSessionOpen(2L)
            assertEquals(PendingPostConnectAction.SelectSession("sess-host-b"), drainedB)
            assertEquals("/srv/host-b", vm.state.value.cwd)
        } finally {
            vm.onAppBackgrounded()
        }

        // WorkspaceInspectorCoordinator ignores stale expectedEpoch on refreshWorkspace & refreshSchedules.
        val wsScope = CoroutineScope(SupervisorJob() + Dispatchers.Unconfined)
        val wsEpoch = AtomicLong(2L)
        val wsState = MutableStateFlow(
            RedstartUiState(activeHostId = "host-b", url = "wss://b.tail123.ts.net/acp", workspaceLoading = false),
        )
        val inspector = WorkspaceInspectorCoordinator(wsScope, wsState, wsEpoch::get) { _, _, _, _ -> }
        try {
            inspector.refreshWorkspace(expectedEpoch = 1L)
            inspector.refreshSchedules(expectedEpoch = 1L)
            assertFalse("Stale refreshWorkspace must not set workspaceLoading=true", wsState.value.workspaceLoading)
        } finally {
            wsScope.cancel()
        }
    }

    @Test
    fun backgroundIndexerCancelAndEpochGuardPreventReArmAndCrossEpochEventDrops() = runBlocking {
        val ctx = RuntimeEnvironment.getApplication()
        val dbFile = ctx.getDatabasePath("redstart_search.db")
        dbFile.delete()
        val searchIndex = SessionSearchIndex(ctx)
        val scope = CoroutineScope(SupervisorJob() + Dispatchers.IO)
        try {
            val indexer = BackgroundSessionIndexer(scope, searchIndex)
            val epoch = AtomicLong(2L)

            // 1. schedule() with stale expectedEpoch returns false and does not launch a job.
            val scheduledStale = indexer.schedule(
                expectedEpoch = 1L,
                currentEpoch = epoch::get,
                clientProvider = { null },
                stateProvider = { RedstartUiState(isConnected = true, activeHostId = "host-b") },
                additionalDirsProvider = { emptyList() },
                mcpServersProvider = { emptyList() },
            )
            assertFalse("Stale epoch schedule must be rejected", scheduledStale)
            assertNull(indexer.activeSessionId)

            // 2. indexOne() with stale expectedGen (after cancel()) never re-arms activeSessionId.
            indexer.cancel()
            val candidate = SessionInfo(id = "shared-sid", title = "S", cwd = "/tmp")
            val loadCalled = AtomicBoolean(false)
            val armedAfterCancel = indexer.indexOne(
                candidate = candidate,
                hostId = "host-a",
                loadSession = { loadCalled.set(true) },
                isStillCurrent = { true },
                expectedEpoch = 1L,
                expectedGen = 0L, // stale generation before cancel()
            )
            assertFalse("Stale generation must not arm indexOne after cancel()", armedAfterCancel)
            assertFalse("loadSession must not run for stale generation", loadCalled.get())
            assertNull(indexer.activeSessionId)

            // 3. While actively indexing on epoch 1, epoch 2 events are NOT captured or suppressed.
            val enteredLoad = CountDownLatch(1)
            val releaseLoad = CountDownLatch(1)
            val indexJob = scope.launch {
                indexer.indexOne(
                    candidate = candidate,
                    hostId = "host-a",
                    loadSession = {
                        enteredLoad.countDown()
                        releaseLoad.await(3, TimeUnit.SECONDS)
                    },
                    isStillCurrent = { true },
                    expectedEpoch = 1L,
                )
            }
            assertTrue("Expected indexOne to enter loadSession", enteredLoad.await(3, TimeUnit.SECONDS))
            assertTrue(indexer.isActiveForEpoch(1L))
            assertFalse("Epoch 2 must NOT be suppressed while epoch 1 indexes", indexer.isActiveForEpoch(2L))
            assertTrue(indexer.isIndexing("shared-sid", epoch = 1L))
            assertFalse(indexer.isIndexing("shared-sid", epoch = 2L))
            assertFalse(
                "Host B delta on epoch 2 with colliding sessionId must NOT be stolen",
                indexer.captureChunk("shared-sid", "Agent", "host-b-live", epoch = 2L),
            )
            assertTrue(indexer.captureChunk("shared-sid", "Agent", "host-a-replay", epoch = 1L))

            // 4. cancel() during loadSession clears state immediately and prevents SQLite write.
            indexer.cancel()
            assertNull(indexer.activeSessionId)
            assertFalse(indexer.isActiveForEpoch(1L))
            releaseLoad.countDown()
            indexJob.join()
            assertTrue(
                "Cancelled indexOne must not write to SQLite",
                searchIndex.search("host-a-replay", hostId = "host-a").isEmpty(),
            )
        } finally {
            scope.cancel()
            searchIndex.close()
            dbFile.delete()
        }

        // 5. RedstartViewModel.handleEvent does NOT drop epoch-2 live events if bgIndexer had epoch-1 active.
        val app = RuntimeEnvironment.getApplication()
        app.getSharedPreferences("redstart_prefs", Context.MODE_PRIVATE).edit().clear().commit()
        val vm = RedstartViewModel(app)
        try {
            val stateField = RedstartViewModel::class.java.getDeclaredField("_state").apply { isAccessible = true }
            @Suppress("UNCHECKED_CAST")
            val vmState = stateField.get(vm) as MutableStateFlow<RedstartUiState>
            val epochField = RedstartViewModel::class.java.getDeclaredField("connectionEpoch").apply { isAccessible = true }
            val vmEpoch = epochField.get(vm) as AtomicLong
            val bgField = RedstartViewModel::class.java.getDeclaredField("bgIndexer").apply { isAccessible = true }
            val bgIndexer = bgField.get(vm) as BackgroundSessionIndexer
            val activeSidField = BackgroundSessionIndexer::class.java.getDeclaredField("activeSessionId").apply { isAccessible = true }
            val activeEpochField = BackgroundSessionIndexer::class.java.getDeclaredField("activeEpoch").apply { isAccessible = true }

            // Simulate epoch 1 active indexer while live connection is epoch 2.
            activeSidField.set(bgIndexer, "sess-bg")
            activeEpochField.set(bgIndexer, 1L)
            vmEpoch.set(2L)
            vmState.update { it.copy(activeHostId = "host-b", sessionId = "sess-b", isConnected = true) }

            vm.eventCoordinator.handleEvent(2L, RedstartEvent.AvailableCommands("sess-b", listOf(SlashCommandInfo("status", "Show status"))))
            vm.eventCoordinator.handleEvent(2L, RedstartEvent.ConfigOptionsUpdated("sess-b", listOf(ConfigOptionInfo("mode", "Mode", null, "code", emptyList()))))
            // Background session config and usage events must NOT overwrite active session "sess-b".
            vm.eventCoordinator.handleEvent(2L, RedstartEvent.ConfigOptionsUpdated("sess-other", listOf(ConfigOptionInfo("mode", "Mode", null, "plan", emptyList()))))
            vm.eventCoordinator.handleEvent(
                2L,
                RedstartEvent.UsageUpdated(
                    sessionId = "sess-other", usedTokens = 999u, maxTokens = 9999u,
                    inputTokens = null, outputTokens = null, thoughtTokens = null,
                    cachedReadTokens = null, cachedWriteTokens = null,
                    costAmount = null, costCurrency = null,
                    rateLimitLabel = null, rateLimitStatus = null,
                    rateLimitUtilization = null, rateLimitResetsAt = null,
                ),
            )
            // Account-wide rate-limit update (sessionId = null) DOES apply to active session.
            vm.eventCoordinator.handleEvent(
                2L,
                RedstartEvent.UsageUpdated(
                    sessionId = null, usedTokens = 0u, maxTokens = 0u,
                    inputTokens = null, outputTokens = null, thoughtTokens = null,
                    cachedReadTokens = null, cachedWriteTokens = null,
                    costAmount = null, costCurrency = null,
                    rateLimitLabel = "5h", rateLimitStatus = "allowed",
                    rateLimitUtilization = 0.01, rateLimitResetsAt = null,
                ),
            )
            vm.eventCoordinator.handleEvent(2L, RedstartEvent.AuthRequired("Sign in", listOf(AuthMethodInfo("m1", "Token", null, "token"))))
            vm.eventCoordinator.handleEvent(2L, RedstartEvent.ProtocolError("Visible error"))

            assertEquals(1, vm.state.value.slashCommands.size)
            assertEquals(1, vm.state.value.configOptions.size)
            assertEquals("code", vm.state.value.configOptions.first().currentValue)
            assertEquals(null, vm.state.value.usedTokens)
            assertEquals(0.01, vm.state.value.sessionUsage?.rateLimitUtilization ?: -1.0, 0.0001)
            assertNotNull(vm.state.value.pendingAuthPrompt)
            assertEquals(1, vm.state.value.items.size)
        } finally {
            vm.onAppBackgrounded()
        }
    }

    @Test
    fun refreshSessionsAndQueueCaptureEpochFirstAndRejectCrossHostFallbackOverwrite() {
        val ctx = RuntimeEnvironment.getApplication()
        val dbFile = ctx.getDatabasePath("redstart_search.db")
        dbFile.delete()
        val searchIndex = SessionSearchIndex(ctx)
        val scope = CoroutineScope(SupervisorJob() + Dispatchers.IO)
        val epoch = AtomicLong(1L)
        val clientRef = AtomicReference<String>("client-host-a")
        val hostASession = SessionInfo(id = "sess-a", title = "Host A", cwd = "/srv/a")
        val hostBSession = SessionInfo(id = "sess-b", title = "Host B", cwd = "/srv/b")
        val state = MutableStateFlow(
            RedstartUiState(
                activeHostId = "host-a",
                url = "wss://a.tail123.ts.net/acp",
                token = "TOK_A",
                sessionId = "sess-a",
                cwd = "/srv/a",
                sessions = listOf(hostASession),
                isConnected = true,
            ),
        )
        val queueStore = PromptQueueStore()
        val silentGate = SilentSnapshotGate()

        val catalogEntered = CountDownLatch(1)
        val releaseCatalog = CountDownLatch(1)
        val listEntered = CountDownLatch(1)
        val releaseList = CountDownLatch(1)
        val listDone = CountDownLatch(1)
        val queueCalls = AtomicInteger(0)
        val catalogCalls = AtomicInteger(0)

        val refresher = SessionRefreshCoordinator(
            scope = scope,
            state = state,
            clientProvider = { clientRef.get() },
            listSessionsFromClient = { client ->
                listEntered.countDown()
                releaseList.await(3, TimeUnit.SECONDS)
                try {
                    if (client == "client-host-a") listOf(hostASession) else listOf(hostBSession)
                } finally {
                    listDone.countDown()
                }
            },
            promptQueueStore = queueStore,
            searchIndex = searchIndex,
            silentSnapshotGate = silentGate,
            callbacks = SessionRefreshCallbacks(
                currentEpoch = epoch::get,
                hasActiveLocalPromptFor = { false },
                onTurnStateSynced = { _, _ -> },
            ),
            api = SessionRefreshApi(
                fetchCatalog = { _, _, _ ->
                    catalogCalls.incrementAndGet()
                    catalogEntered.countDown()
                    releaseCatalog.await(3, TimeUnit.SECONDS)
                    null
                },
                fetchAgents = { _, _ -> null },
                fetchQueue = { _, _, _ ->
                    queueCalls.incrementAndGet()
                    listOf(QueuedFollowUp(id = "q-stale", text = "stale prompt", displayLabel = "stale prompt"))
                },
                fetchActiveTurns = { _, _ -> null },
                fetchSnapshot = { _, _, _, _ -> null },
            ),
        )

        try {
            // 1. Stale expectedEpoch on refreshSessions & refreshQueueForSession is immediately ignored.
            epoch.set(2L)
            refresher.refreshSessions(expectedEpoch = 1L)
            refresher.refreshQueueForSession("sess-a", expectedEpoch = 1L)
            assertEquals("Stale expectedEpoch must not invoke fetchCatalog", 0, catalogCalls.get())
            assertEquals("Stale expectedEpoch must not invoke fetchQueue", 0, queueCalls.get())

            // 2. Host A refreshSessions enters RPC fallback, then Host B swaps in BEFORE listSessions returns.
            epoch.set(3L)
            clientRef.set("client-host-a")
            releaseCatalog.countDown() // let fetchCatalog return null immediately
            refresher.refreshSessions(expectedEpoch = 3L)
            assertTrue("Expected RPC fallback to enter listSessions", listEntered.await(3, TimeUnit.SECONDS))

            // Switch to Host B while Host A's listSessionsParsed() is in flight!
            clientRef.set("client-host-b")
            epoch.set(4L)
            state.update {
                it.copy(
                    activeHostId = "host-b",
                    url = "wss://b.tail123.ts.net/acp",
                    token = "TOK_B",
                    sessionId = "sess-b",
                    cwd = "/srv/b",
                    sessions = listOf(hostBSession),
                )
            }
            releaseList.countDown()
            assertTrue("Expected listSessions to finish", listDone.await(3, TimeUnit.SECONDS))

            // Wait briefly for coroutine post-processing via state stability check (sync on a no-op IO job).
            runBlocking {
                val barrier = scope.launch(Dispatchers.IO) {}
                barrier.join()
            }
            assertEquals(
                "Host A RPC fallback session list MUST NOT overwrite Host B's sessions",
                listOf("sess-b"),
                state.value.sessions.map { it.id },
            )

            // 3. Even if epoch somehow matched, swapping activeClient prevents stale client overwrite.
            val list2Entered = CountDownLatch(1)
            val releaseList2 = CountDownLatch(1)
            val list2Done = CountDownLatch(1)
            val refresher2 = SessionRefreshCoordinator(
                scope = scope,
                state = state,
                clientProvider = { clientRef.get() },
                listSessionsFromClient = {
                    list2Entered.countDown()
                    releaseList2.await(3, TimeUnit.SECONDS)
                    try {
                        listOf(hostASession)
                    } finally {
                        list2Done.countDown()
                    }
                },
                promptQueueStore = queueStore,
                searchIndex = searchIndex,
                silentSnapshotGate = silentGate,
                callbacks = SessionRefreshCallbacks(
                    currentEpoch = epoch::get,
                    hasActiveLocalPromptFor = { false },
                    onTurnStateSynced = { _, _ -> },
                ),
                api = SessionRefreshApi(
                    fetchCatalog = { _, _, _ -> null },
                    fetchAgents = { _, _ -> null },
                ),
            )
            clientRef.set("client-host-a-old")
            refresher2.refreshSessions(expectedEpoch = 4L)
            assertTrue(list2Entered.await(3, TimeUnit.SECONDS))
            clientRef.set("client-host-b-new")
            releaseList2.countDown()
            assertTrue(list2Done.await(3, TimeUnit.SECONDS))
            runBlocking { scope.launch(Dispatchers.IO) {}.join() }
            assertEquals(
                "Swapped client must block stale listSessions result even within same epoch",
                listOf("sess-b"),
                state.value.sessions.map { it.id },
            )
        } finally {
            scope.cancel()
            searchIndex.close()
            dbFile.delete()
        }
    }
}
