package cc.westness.redstart

import android.content.Context
import android.content.Intent
import android.database.sqlite.SQLiteDatabase
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.flow.MutableStateFlow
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
import uniffi.redstart_core.ServerHandshakeEventInfo
import uniffi.redstart_core.SessionInfo
import java.io.InputStream
import java.util.concurrent.CountDownLatch
import java.util.concurrent.Executors
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicInteger
import java.util.concurrent.atomic.AtomicLong

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class MultiHostRound1RegressionTest {

    @Test
    fun spoofedServerHostIdCannotStealTokenOrHijackSavedHostAcrossOrigins() {
        val victim = SavedHostProfile(
            id = "host-victim",
            serverHostId = "rs-victim-uuid",
            name = "Workstation",
            baseUrl = "wss://workstation.tail123.ts.net:8444/acp",
            defaultCwd = "/home/dev",
            token = "SECRET_VICTIM_TOKEN",
        )
        val snap = RedstartUiState(
            activeHostId = victim.id,
            url = victim.baseUrl,
            token = victim.token,
            savedHosts = listOf(victim),
        )

        // 1. Rogue LAN mDNS advertisement claiming victim's serverHostId on attacker origin.
        val rogueLan = DiscoveredLanHost(
            name = "Workstation",
            url = "wss://attacker.example/acp",
            cwd = "/tmp",
            serverHostId = victim.serverHostId,
        )
        val lanParams = HostTargetResolver.resolveDiscoveredLanConnect(snap, rogueLan)
        assertNotNull(lanParams)
        assertNull("LAN spoof must never inherit victim token", lanParams!!.token)
        assertNull("LAN spoof must never match victim host profile", lanParams.targetHostId)

        // 2. Tokenless pairing URI claiming victim's serverHostId on attacker origin.
        val roguePairing = "redstart://connect?url=wss%3A%2F%2Fattacker.example%2Facp&host_id=rs-victim-uuid"
        val rogueParsed = uniffi.redstart_core.PairingConfig(
            url = "wss://attacker.example/acp",
            name = null,
            cwd = null,
            token = null,
            hostId = "rs-victim-uuid",
        )
        val pairingParams = HostTargetResolver.resolvePairingPayloadConnect(snap, roguePairing) { rogueParsed }
        assertNotNull(pairingParams)
        assertNull(pairingParams!!.token)
        assertNull(pairingParams.targetHostId)

        // Also confirm PairingConfirmationRequest cannot match victim host across origins.
        val confirmParams = HostTargetResolver.resolveConfirmPairingConnect(
            snap,
            PairingConfirmationRequest(
                url = "wss://attacker.example/acp",
                name = "Attacker",
                cwd = ".",
                token = null,
                serverHostId = victim.serverHostId,
            ),
        )
        assertNotNull(confirmParams)
        assertNull(confirmParams!!.token)
        assertNull(confirmParams.targetHostId)

        // 3. resolveOrCreateTargetHost never reuses token when canonical origin/subpath changes.
        val changedOrigin = HostTargetResolver.resolveOrCreateTargetHost(
            hosts = listOf(victim),
            url = "wss://attacker.example/acp",
            preferredHostId = victim.id,
            serverHostId = victim.serverHostId,
            fallbackToken = null,
        )
        assertEquals("", changedOrigin.token)

        // 4. Same canonical origin/subpath legitimately reuses token.
        val sameOriginAgent = HostTargetResolver.resolveOrCreateTargetHost(
            hosts = listOf(victim),
            url = "wss://workstation.tail123.ts.net:8444/acp/claude",
            preferredHostId = victim.id,
            fallbackToken = null,
        )
        assertEquals("SECRET_VICTIM_TOKEN", sameOriginAgent.token)

        // 5. upsertHost never deletes an unrelated saved host on serverHostId collision.
        val secondInstance = SavedHostProfile(
            id = "host-second",
            serverHostId = victim.serverHostId,
            name = "SecondPort",
            baseUrl = "wss://workstation.tail123.ts.net:8445/acp",
            token = "SECOND_TOKEN",
        )
        val merged = HostProfileStore.upsertHost(listOf(victim), secondInstance)
        assertEquals(2, merged.size)
        assertTrue(merged.any { it.id == victim.id && it.token == "SECRET_VICTIM_TOKEN" })
    }

    @Test
    fun pathTraversalBlockedInServerUrlResolverAndRawQrPayloads() {
        val hostA = "wss://proxy.tail123.ts.net/host-a/acp"
        val traversals = listOf(
            "wss://proxy.tail123.ts.net/host-a/acp/../../host-b/acp",
            "wss://proxy.tail123.ts.net/host-a/acp/%2e%2e/%2e%2e/host-b/acp",
            "wss://proxy.tail123.ts.net/host-a/acp/.%2e/host-b/acp",
            "wss://proxy.tail123.ts.net/host-a/acp/./claude",
            "wss://proxy.tail123.ts.net/host-a/acp%2f..%2fhost-b/acp",
            "wss://proxy.tail123.ts.net/host-a/acp%5c..%5chost-b/acp",
            "wss://proxy.tail123.ts.net//host-a/acp",
            "wss://proxy.tail123.ts.net/host-a/acp\\evil",
            "wss://proxy.tail123.ts.net/host-a/acp/%00",
        )
        traversals.forEach { bad ->
            assertNull("Expected parseValidatedWsUri to reject $bad", ServerUrlResolver.parseValidatedWsUri(bad))
            assertFalse("Expected canReuseTokenFor to reject $bad", ServerUrlResolver.canReuseTokenFor(hostA, bad))
            assertFalse("Expected isSameHostTarget to reject $bad", ServerUrlResolver.isSameHostTarget(hostA, bad))
        }

        // Legitimate agent ID with a dot in the name remains allowed.
        assertTrue(
            ServerUrlResolver.canReuseTokenFor(
                hostA,
                "wss://proxy.tail123.ts.net/host-a/acp/claude-3.5",
            ),
        )

        // Raw QR payloads reject userinfo, traversal, BiDi chars, and non-loopback ws://?token=.
        val saved = SavedHostProfile(id = "h1", name = "ProxyA", baseUrl = hostA, token = "TOK_A")
        val snap = RedstartUiState(savedHosts = listOf(saved))
        assertNull(HostTargetResolver.resolvePairingPayloadConnect(snap, "wss://proxy.tail123.ts.net/host-a/acp/../../host-b/acp") { null })
        assertNull(HostTargetResolver.resolvePairingPayloadConnect(snap, "wss://user@proxy.tail123.ts.net/host-a/acp") { null })
        assertNull(HostTargetResolver.resolvePairingPayloadConnect(snap, "wss://proxy.tail123.ts.net/\u202Ehost-a/acp") { null })
        assertNull(HostTargetResolver.resolvePairingPayloadConnect(snap, "ws://10.0.0.5:9123/acp?token=secret") { null })

        // Loopback ws:// with embedded token and valid wss:// subpath are accepted.
        assertNotNull(HostTargetResolver.resolvePairingPayloadConnect(snap, "ws://127.0.0.1:9123/acp?token=secret") { null })
        val validRaw = HostTargetResolver.resolvePairingPayloadConnect(snap, "wss://proxy.tail123.ts.net/host-a/acp/codex") { null }
        assertNotNull(validRaw)
        assertEquals("TOK_A", validRaw!!.token)
    }

    @Test
    fun tailnetHostsParserRejectsNonWsAndUserinfoUrlsAcrossUniffiBoundary() {
        val raw = """
            {
              "self_host": { "host_id": "h1", "host_name": "bazzite" },
              "tailscale_available": true,
              "discovered_peers": [
                { "ws_url": "wss://gpu.ts.net/acp", "host_name": "gpu" },
                { "ws_url": "https://evil.example/acp", "host_name": "evil" },
                { "ws_url": "wss://user:pass@evil.ts.net/acp", "host_name": "userinfo" }
              ]
            }
        """.trimIndent()
        val parsed = TailnetHostsClient.parseJson(raw)
        assertNotNull(parsed)
        assertEquals(1, parsed!!.discoveredPeers.size)
        assertEquals("gpu", parsed.discoveredPeers[0].hostName)
    }

    @Test
    fun applyHandshakeIdentityRespectsEpochHostIdAndDoesNotDeleteCollidingHost() {
        val ctx = RuntimeEnvironment.getApplication()
        val prefs = ctx.getSharedPreferences("handshake_race_${System.nanoTime()}", Context.MODE_PRIVATE)
        val searchIndex = SessionSearchIndex(ctx)
        val scope = CoroutineScope(SupervisorJob() + Dispatchers.Unconfined)
        val epoch = AtomicLong(1L)
        try {
            val hostA = SavedHostProfile(
                id = "host-a",
                serverHostId = "rs-host-a",
                name = "HostA",
                baseUrl = "wss://a.tail123.ts.net:8444/acp",
                token = "TOK_A",
            )
            val hostB = SavedHostProfile(
                id = "host-b",
                name = "Redstart",
                baseUrl = "wss://b.tail123.ts.net:8444/acp",
                token = "TOK_B",
            )
            val state = MutableStateFlow(
                RedstartUiState(activeHostId = hostB.id, hostName = hostB.name, savedHosts = listOf(hostA, hostB)),
            )
            val coord = HostManagerCoordinator(prefs, scope, state, searchIndex, epoch::get)

            val handshakeFromA = ServerHandshakeEventInfo(
                serverVersion = "0.2.0",
                serverApiVersion = 1u,
                minClientApiVersion = 1u,
                clientApiVersion = 1u,
                minServerApiVersion = 1u,
                capabilities = emptyList(),
                hostOs = "linux",
                hostId = "rs-host-a",
                hostName = "HostA-Server",
                tailnetDnsName = "a.tail123.ts.net",
                legacyUnversioned = false,
                supportsSelfUpdate = false,
                compatibility = uniffi.redstart_core.ServerCompatibilityKind.COMPATIBLE,
                message = null,
            )

            // 1. Stale epoch from Host A after switching to Host B (epoch=2) must be ignored.
            epoch.set(2L)
            coord.applyHandshakeIdentity(expectedEpoch = 1L, expectedHostId = hostA.id, handshake = handshakeFromA)
            assertEquals("Redstart", state.value.savedHosts.first { it.id == hostB.id }.name)
            assertNull(state.value.savedHosts.first { it.id == hostB.id }.serverHostId)
            assertEquals(2, state.value.savedHosts.size)

            // 2. Even on current epoch for Host B, a colliding serverHostId from another origin must
            //    not be adopted and must NEVER delete Host A.
            coord.applyHandshakeIdentity(expectedEpoch = 2L, expectedHostId = hostB.id, handshake = handshakeFromA)
            assertEquals(2, state.value.savedHosts.size)
            assertTrue(state.value.savedHosts.any { it.id == hostA.id && it.token == "TOK_A" })
            assertNull(state.value.savedHosts.first { it.id == hostB.id }.serverHostId)
            assertEquals("HostA-Server", state.value.savedHosts.first { it.id == hostB.id }.name)

            // 3. Stale updateHostMeta with old epoch must be ignored.
            coord.updateHostMeta(hostB.id, setOf("s1"), setOf("s2"), expectedEpoch = 1L)
            assertTrue(state.value.savedHosts.first { it.id == hostB.id }.pinnedSessionIds.isEmpty())
        } finally {
            scope.cancel()
            searchIndex.close()
        }
    }

    @Test
    fun staleConnectSessionMetaCannotOverwriteSwitchedHostPersistedOrLiveMetadata() {
        val ctx = RuntimeEnvironment.getApplication()
        val prefs = ctx.getSharedPreferences("connect_meta_race_${System.nanoTime()}", Context.MODE_PRIVATE)
        val searchIndex = SessionSearchIndex(ctx)
        val scope = CoroutineScope(SupervisorJob() + Dispatchers.Unconfined)
        val epoch = AtomicLong(2L)
        try {
            val hostA = SavedHostProfile(
                id = "host-a",
                name = "HostA",
                baseUrl = "wss://a.tail123.ts.net:8444/acp",
                pinnedSessionIds = setOf("a-pin-old"),
                archivedSessionIds = setOf("a-arch-old"),
            )
            val hostB = SavedHostProfile(
                id = "host-b",
                name = "HostB",
                baseUrl = "wss://b.tail123.ts.net:8444/acp",
                pinnedSessionIds = setOf("b-pin"),
                archivedSessionIds = setOf("b-arch"),
            )
            HostProfileStore.saveRegistry(prefs, HostRegistryState(activeHostId = hostB.id, hosts = listOf(hostA, hostB)))
            val state = MutableStateFlow(
                RedstartUiState(
                    activeHostId = hostB.id,
                    savedHosts = listOf(hostA, hostB),
                    pinnedSessionIds = hostB.pinnedSessionIds,
                    archivedSessionIds = hostB.archivedSessionIds,
                ),
            )
            val coord = HostManagerCoordinator(prefs, scope, state, searchIndex, epoch::get)

            // 1. Stale epoch from Host A after switching to Host B (epoch=2) must fail closed.
            assertFalse(
                coord.applyConnectSessionMeta(
                    hostId = hostA.id,
                    pinned = setOf("a-pin-new"),
                    archived = setOf("a-arch-new"),
                    expectedEpoch = 1L,
                    isSelectionCurrent = { true },
                ),
            )
            // 2. Mismatched hostId even on current epoch must fail closed.
            assertFalse(
                coord.applyConnectSessionMeta(
                    hostId = hostA.id,
                    pinned = setOf("a-pin-new"),
                    archived = setOf("a-arch-new"),
                    expectedEpoch = 2L,
                    isSelectionCurrent = { true },
                ),
            )
            // 3. Superseded selection on current epoch/host must fail closed.
            assertFalse(
                coord.applyConnectSessionMeta(
                    hostId = hostB.id,
                    pinned = setOf("stale-pin"),
                    archived = setOf("stale-arch"),
                    expectedEpoch = 2L,
                    isSelectionCurrent = { false },
                ),
            )

            // Host B's live UI state and persisted SharedPreferences remain completely intact.
            assertEquals(setOf("b-pin"), state.value.pinnedSessionIds)
            assertEquals(setOf("b-arch"), state.value.archivedSessionIds)
            val persistedBefore = HostProfileStore.loadAndMigrate(prefs).hosts.first { it.id == hostB.id }
            assertEquals(setOf("b-pin"), persistedBefore.pinnedSessionIds)
            assertEquals(setOf("b-arch"), persistedBefore.archivedSessionIds)

            // 4. Current epoch + active host + current selection commits atomically to both state and prefs.
            assertTrue(
                coord.applyConnectSessionMeta(
                    hostId = hostB.id,
                    pinned = setOf("b-pin-2"),
                    archived = setOf("b-arch-2"),
                    expectedEpoch = 2L,
                    isSelectionCurrent = { true },
                ),
            )
            assertEquals(setOf("b-pin-2"), state.value.pinnedSessionIds)
            assertEquals(setOf("b-arch-2"), state.value.archivedSessionIds)
            val persistedAfter = HostProfileStore.loadAndMigrate(prefs).hosts.first { it.id == hostB.id }
            assertEquals(setOf("b-pin-2"), persistedAfter.pinnedSessionIds)
            assertEquals(setOf("b-arch-2"), persistedAfter.archivedSessionIds)
        } finally {
            scope.cancel()
            searchIndex.close()
        }
    }

    @Test
    fun notificationActionsAndQuickReplyFailClosedOnBlankActiveHostId() {
        val ctx = RuntimeEnvironment.getApplication()
        TurnActionBridge.resetForTest(defaultForeground = false)
        try {
            var permHostSeen: String? = "UNSET"
            var permCalled = false
            var cancelHostSeen: String? = "UNSET"
            var cancelCalled = false
            TurnActionBridge.registerNotificationHandlers(
                owner = this,
                onCancelTurn = { it() },
                onPermissionDecision = { _, _, s -> s() },
                onQuickReply = null,
                activeHostIdProvider = { "" },
                onCancelTurnForHost = { h, s -> cancelHostSeen = h; cancelCalled = true; s() },
                onPermissionDecisionForHost = { h, _, _, s -> permHostSeen = h; permCalled = true; s() },
            )

            // Blank activeHostId with explicit EXTRA_HOST_ID must fail closed.
            val permIntent = Intent(ctx, NotificationActionReceiver::class.java).apply {
                action = RedstartNotifications.ACTION_PERMISSION_APPROVE
                putExtra(RedstartNotifications.EXTRA_REQUEST_ID, 1L)
                putExtra(RedstartNotifications.EXTRA_OPTION_ID, "allow_once")
                putExtra(RedstartNotifications.EXTRA_HOST_ID, "host-a")
            }
            NotificationActionReceiver().onReceive(ctx, permIntent)
            assertFalse("Permission action must fail closed when activeHostId is blank", permCalled)

            val stopIntent = Intent(ctx, NotificationActionReceiver::class.java).apply {
                action = RedstartNotifications.ACTION_STOP_TURN
                putExtra(RedstartNotifications.EXTRA_HOST_ID, "host-a")
            }
            NotificationActionReceiver().onReceive(ctx, stopIntent)
            assertFalse("Stop action must fail closed when activeHostId is blank", cancelCalled)

            // Matching activeHostId forwards targetHost to host-scoped callbacks.
            TurnActionBridge.activeHostIdProvider = { "host-a" }
            NotificationActionReceiver().onReceive(ctx, permIntent)
            assertTrue(permCalled)
            assertEquals("host-a", permHostSeen)
            NotificationActionReceiver().onReceive(ctx, stopIntent)
            assertTrue(cancelCalled)
            assertEquals("host-a", cancelHostSeen)

            // Quick-Reply dispatch also fails closed when activeHostId is blank.
            val env = NotificationQuickReply.QuickReplyDispatchEnv(
                appContext = ctx,
                state = RedstartUiState(activeHostId = "", isConnected = true, sessionId = "s1"),
                scope = CoroutineScope(Dispatchers.Unconfined),
                sendBackgroundPrompt = { _, _, _ -> },
                sendActiveSessionText = { _, _ -> true },
                onBackgroundDispatched = {},
                onBackgroundError = {},
                onBackgroundFinished = {},
            )
            assertFalse(
                NotificationQuickReply.dispatchFromViewModel(
                    env,
                    QuickReplyBroadcast(sessionId = "s1", replyText = "hi", notifId = 1, hostId = "host-a"),
                ),
            )
        } finally {
            TurnActionBridge.resetForTest(defaultForeground = true)
        }
    }

    @Test
    fun explicitCrossHostSessionTargetOverridesRemotePreferredAndSynthesizesFallback() {
        val sessions = listOf(
            SessionInfo(id = "s-remote", title = "Remote Active", cwd = "/srv/a"),
            SessionInfo(id = "s-target", title = "Notified", cwd = "/srv/b"),
        )
        val remoteState = ClientStateUi(
            activeAgentId = "claude",
            activeSessionId = "s-remote",
            activeCwd = "/srv/a",
            lastSessionsByAgent = mapOf("claude" to "s-remote"),
            busySendMode = null,
        )

        // Explicit notification target overrides remotePreferred.
        val picked = HostTargetResolver.resolveConnectTargetSession(
            sessions = sessions,
            remoteState = remoteState,
            currentAgentId = "claude",
            preferredSessionId = "s-target",
            explicitSessionTarget = true,
            pendingAction = null,
            fallbackCwd = "/srv",
        )
        assertEquals("s-target", picked.targetSession?.id)
        assertEquals("/srv/b", picked.effectiveCwd)

        // When explicit target is absent from first page of sessions, synthesize fallback SessionInfo.
        val missing = HostTargetResolver.resolveConnectTargetSession(
            sessions = listOf(SessionInfo(id = "s-remote", title = "Remote", cwd = "/srv/a")),
            remoteState = remoteState,
            currentAgentId = "claude",
            preferredSessionId = "s-older-notified",
            explicitSessionTarget = true,
            pendingAction = null,
            fallbackCwd = "/srv/fallback",
        )
        assertEquals("s-older-notified", missing.targetSession?.id)
        assertEquals("/srv/fallback", missing.effectiveCwd)
    }

    @Test
    fun concurrentV1ToV2MigrationPreservesHostsAndStableLegacySearchHostId() {
        val ctx = RuntimeEnvironment.getApplication()
        val prefs = ctx.getSharedPreferences("concurrent_v1_v2_${System.nanoTime()}", Context.MODE_PRIVATE)
        prefs.edit()
            .putString("url", "wss://workstation.tail123.ts.net:8444/acp")
            .putString("host_name", "Workstation")
            .putString("token", "tok-1")
            .commit()

        val threads = 6
        val start = CountDownLatch(1)
        val pool = Executors.newFixedThreadPool(threads)
        try {
            val futures = (0 until threads).map {
                pool.submit<HostRegistryState> {
                    start.await(2, TimeUnit.SECONDS)
                    HostProfileStore.loadAndMigrate(prefs)
                }
            }
            start.countDown()
            val results = futures.map { it.get(5, TimeUnit.SECONDS) }
            val firstId = results.first().activeHostId
            assertTrue(firstId.isNotBlank())
            results.forEach { state ->
                assertEquals(1, state.hosts.size)
                assertEquals(firstId, state.activeHostId)
                assertEquals("tok-1", state.activeHost?.token)
            }
            // Stable legacy search migration host ID persists even after switching active host.
            assertEquals(firstId, HostProfileStore.legacySearchHostId(prefs))
            val hostB = SavedHostProfile(id = "host-b", name = "HostB", baseUrl = "wss://b.tail123.ts.net:8444/acp")
            HostProfileStore.saveRegistry(prefs, HostRegistryState(activeHostId = hostB.id, hosts = results.first().hosts + hostB))
            assertEquals(firstId, HostProfileStore.legacySearchHostId(prefs))

            // Lazy SQLite v2->v3 upgrade attributes legacy turns to firstId (Host A), not Host B,
            // and clears LEGACY_SEARCH_HOST_ID_KEY only after v3 succeeds.
            val dbFile = ctx.getDatabasePath("redstart_search.db")
            dbFile.parentFile?.mkdirs()
            dbFile.delete()
            val v2 = SQLiteDatabase.openOrCreateDatabase(dbFile, null)
            v2.version = 2
            v2.execSQL("CREATE VIRTUAL TABLE session_turns USING fts4(session_id, sender, body, tokenize=unicode61)")
            v2.execSQL("CREATE TABLE indexed_sessions (session_id TEXT PRIMARY KEY, indexed_at INTEGER NOT NULL)")
            v2.execSQL("INSERT INTO session_turns (session_id, sender, body) VALUES ('s1', 'Agent', 'legacy secret token needle')")
            v2.execSQL("INSERT INTO indexed_sessions (session_id, indexed_at) VALUES ('s1', 42)")
            v2.close()

            val searchIndex = SessionSearchIndex(
                context = ctx,
                legacyMigrationHostId = HostProfileStore.legacySearchHostId(prefs) ?: hostB.id,
                onSchemaV3Ready = { HostProfileStore.clearLegacySearchHostId(prefs) },
            )
            try {
                assertEquals(setOf("s1"), searchIndex.search("needle", hostId = firstId).keys)
                assertTrue(searchIndex.search("needle", hostId = hostB.id).isEmpty())
                assertNull(HostProfileStore.legacySearchHostId(prefs))
            } finally {
                searchIndex.close()
                dbFile.delete()
            }
        } finally {
            pool.shutdownNow()
        }
    }

    @Test
    fun sessionDraftStoreEvictsDeletedHostWithoutTouchingOtherHosts() {
        val store = SessionDraftStore()
        store.mergeText("host-a", "s1", "private host A draft")
        store.mergeText("host-b", "s1", "host B draft")
        store.evictHost("host-a")
        assertEquals("", store.get("host-a", "s1").text)
        assertEquals("host B draft", store.get("host-b", "s1").text)
    }

    @Test
    fun selectHostAndSessionForDeletedHostDoesNotLeakDraftToActiveHost() {
        val app = RuntimeEnvironment.getApplication()
        val prefs = app.getSharedPreferences("redstart_prefs", Context.MODE_PRIVATE)
        prefs.edit().clear().commit()
        val hostB = SavedHostProfile(id = "host-b", name = "HostB", baseUrl = "wss://b.tail123.ts.net:8444/acp")
        HostProfileStore.saveRegistry(prefs, HostRegistryState(activeHostId = hostB.id, hosts = listOf(hostB)))

        val vm = RedstartViewModel(app)
        try {
            vm.updateComposerDraft("host B draft")
            vm.selectHostAndSession(hostId = "host-deleted-a", sessionId = "sess-a", prefillDraft = "secret host A reply")
            assertEquals("host B draft", vm.state.value.composerDraft)
            assertEquals("Saved host is no longer available", vm.state.value.bannerMessage)
        } finally {
            TurnActionBridge.unregisterHandlers(vm)
            prefs.edit().clear().commit()
        }
    }

    @Test
    fun concurrentHostManagerMutationsSerializeWithoutLostUpdates() {
        val ctx = RuntimeEnvironment.getApplication()
        val prefs = ctx.getSharedPreferences("coord_serial_${System.nanoTime()}", Context.MODE_PRIVATE)
        val searchIndex = SessionSearchIndex(ctx)
        val scope = CoroutineScope(SupervisorJob() + Dispatchers.Unconfined)
        val epoch = AtomicLong(1L)
        try {
            val host = SavedHostProfile(id = "h1", name = "Box", baseUrl = "wss://box.tail123.ts.net:8444/acp")
            val state = MutableStateFlow(RedstartUiState(activeHostId = host.id, savedHosts = listOf(host)))
            val coord = HostManagerCoordinator(prefs, scope, state, searchIndex, epoch::get)

            val pool = Executors.newFixedThreadPool(4)
            val start = CountDownLatch(1)
            val errors = AtomicInteger(0)
            try {
                val futures = (0 until 8).map { i ->
                    pool.submit {
                        start.await(2, TimeUnit.SECONDS)
                        runCatching {
                            coord.rememberAgentSession("h1", "agent-$i", "sess-$i")
                        }.onFailure { errors.incrementAndGet() }
                    }
                }
                start.countDown()
                futures.forEach { it.get(5, TimeUnit.SECONDS) }
            } finally {
                pool.shutdownNow()
            }
            assertEquals(0, errors.get())
            val sessions = state.value.savedHosts.first().lastSessionsByAgent
            assertEquals(8, sessions.size)
            for (i in 0 until 8) {
                assertEquals("sess-$i", sessions["agent-$i"])
            }
        } finally {
            scope.cancel()
            searchIndex.close()
        }
    }

    @Test
    fun backgroundIndexerSkipsWriteWhenStaleOrDisconnectedDuringLoad() = runBlocking {
        val ctx = RuntimeEnvironment.getApplication()
        val dbFile = ctx.getDatabasePath("redstart_search.db")
        dbFile.delete()
        val searchIndex = SessionSearchIndex(ctx)
        val scope = CoroutineScope(SupervisorJob() + Dispatchers.Unconfined)
        try {
            // Case 1: Host A is deleted/cleared while loadSessionFull fails with disconnect error.
            // indexOne must NOT resurrect an indexed_sessions row for deleted host-a.
            val indexer = BackgroundSessionIndexer(scope, searchIndex)
            val candidate = SessionInfo(id = "s-deleted", title = "S1", cwd = "/tmp")
            var current = true
            val ok1 = indexer.indexOne(
                candidate = candidate,
                hostId = "host-a",
                loadSession = {
                    searchIndex.clearHost("host-a")
                    current = false
                    throw IllegalStateException("Disconnected during host switch")
                },
                isStillCurrent = { current },
            )
            assertFalse(ok1)
            assertTrue(
                "Deleted host must not have indexed_sessions row resurrected",
                searchIndex.getIndexedSessionIds("host-a").isEmpty(),
            )

            // Case 2: Existing indexed session must NOT be wiped by empty write if host switched
            // right as loadSessionFull returned.
            searchIndex.indexSessionMessages("s-keep", listOf("Agent" to "precious needle"), hostId = "host-a")
            var stillActive = true
            val ok2 = indexer.indexOne(
                candidate = SessionInfo(id = "s-keep", title = "Keep", cwd = "/tmp"),
                hostId = "host-a",
                loadSession = {
                    indexer.cancel()
                    stillActive = false
                },
                isStillCurrent = { stillActive },
            )
            assertFalse(ok2)
            assertEquals(setOf("s-keep"), searchIndex.search("needle", hostId = "host-a").keys)
        } finally {
            scope.cancel()
            searchIndex.close()
            dbFile.delete()
        }
    }

    @Test
    fun deleteHostProfileDoesNotBleedDraftToFallbackAndTearsDownLastHost() {
        val app = RuntimeEnvironment.getApplication()
        val prefs = app.getSharedPreferences("redstart_prefs", Context.MODE_PRIVATE)
        prefs.edit().clear().commit()
        val hostA = SavedHostProfile(
            id = "host-a",
            name = "HostA",
            baseUrl = "wss://a.tail123.ts.net:8444/acp",
            lastSessionId = "shared-sid",
        )
        val hostB = SavedHostProfile(
            id = "host-b",
            name = "HostB",
            baseUrl = "wss://b.tail123.ts.net:8444/acp",
            lastSessionId = "shared-sid",
        )
        HostProfileStore.saveRegistry(prefs, HostRegistryState(activeHostId = hostA.id, hosts = listOf(hostA, hostB)))

        val vm = RedstartViewModel(app)
        try {
            vm.updateComposerDraft("secret draft for deleted host A")
            vm.deleteHostProfile(hostA.id)

            // Active host switches cleanly to Host B with empty composer (no draft bleed from deleted Host A).
            assertEquals(hostB.id, vm.state.value.activeHostId)
            assertEquals(1, vm.state.value.savedHosts.size)
            assertEquals("", vm.state.value.composerDraft)

            // Deleting the last remaining host clears activeHostId, opens editor, and starts LAN discovery.
            vm.deleteHostProfile(hostB.id)
            assertEquals("", vm.state.value.activeHostId)
            assertTrue(vm.state.value.savedHosts.isEmpty())
            assertTrue(vm.state.value.showConnectionEditor)
            assertEquals("Not connected", vm.state.value.connectionState)
        } finally {
            TurnActionBridge.unregisterHandlers(vm)
            prefs.edit().clear().commit()
        }
    }

    @Test
    fun sqliteV2ToV3MigrationPropagatesErrorAndRollsBackAtomically() {
        val ctx = RuntimeEnvironment.getApplication()
        val dbFile = ctx.getDatabasePath("redstart_search.db")
        dbFile.parentFile?.mkdirs()
        dbFile.delete()

        // Create a malformed v2 DB where session_turns is missing the expected `body` column,
        // simulating a SQLite error during migration. onUpgrade must throw and roll back cleanly
        // rather than silently dropping data and advancing user_version to 3.
        val v2 = SQLiteDatabase.openOrCreateDatabase(dbFile, null)
        v2.version = 2
        v2.execSQL("CREATE TABLE indexed_sessions (session_id TEXT PRIMARY KEY, indexed_at INTEGER NOT NULL)")
        v2.execSQL("INSERT INTO indexed_sessions (session_id, indexed_at) VALUES ('s-legacy', 1000)")
        v2.execSQL("CREATE TABLE session_turns (session_id TEXT, sender TEXT)")
        v2.close()

        var readyCalled = false
        val index = SessionSearchIndex(ctx, legacyMigrationHostId = "host-a", onSchemaV3Ready = { readyCalled = true })
        try {
            val threw = runCatching { index.writableDatabase }.isFailure
            assertTrue("Migration error must propagate so SQLite rolls back transaction", threw)
            assertFalse("onSchemaV3Ready must not fire when upgrade failed", readyCalled)
        } finally {
            index.close()
        }

        // Verify DB stayed at version 2 with legacy indexed_sessions intact.
        val check = SQLiteDatabase.openDatabase(dbFile.path, null, SQLiteDatabase.OPEN_READONLY)
        try {
            assertEquals(2, check.version)
            check.rawQuery("SELECT COUNT(*) FROM indexed_sessions", null).use { c ->
                assertTrue(c.moveToFirst())
                assertEquals(1, c.getInt(0))
            }
        } finally {
            check.close()
            dbFile.delete()
        }
    }
}
