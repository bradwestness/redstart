package cc.westness.redstart

import android.content.Context
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.update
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
import uniffi.redstart_core.QueuedPromptSnapshot
import uniffi.redstart_core.RedstartEvent
import uniffi.redstart_core.ServerHandshakeEventInfo
import uniffi.redstart_core.SessionInfo
import uniffi.redstart_core.SlashCommandInfo
import java.util.concurrent.atomic.AtomicLong

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class MultiHostRound2RegressionTest {

    private fun sampleHandshake(hostId: String, hostName: String = "Server"): ServerHandshakeEventInfo =
        ServerHandshakeEventInfo(
            serverVersion = "0.2.0",
            serverApiVersion = 1u,
            minClientApiVersion = 1u,
            clientApiVersion = 1u,
            minServerApiVersion = 1u,
            capabilities = emptyList(),
            hostOs = "linux",
            hostId = hostId,
            hostName = hostName,
            tailnetDnsName = "proxy.tail123.ts.net",
            legacyUnversioned = false,
            supportsSelfUpdate = false,
            compatibility = uniffi.redstart_core.ServerCompatibilityKind.COMPATIBLE,
            message = null,
        )

    @Test
    fun serverHostIdCollisionBlockedAcrossOriginsSubpathsPersistResolveAndEdit() {
        val ctx = RuntimeEnvironment.getApplication()
        val prefs = ctx.getSharedPreferences("r2_collision_${System.nanoTime()}", Context.MODE_PRIVATE)
        val searchIndex = SessionSearchIndex(ctx)
        val scope = CoroutineScope(SupervisorJob() + Dispatchers.Unconfined)
        val epoch = AtomicLong(1L)
        try {
            val hostA = SavedHostProfile(
                id = "host-a",
                serverHostId = "rs-victim-uuid",
                name = "TeamA",
                baseUrl = "wss://proxy.tail123.ts.net/team-a/acp",
                token = "TOK_A",
            )
            val hostB = SavedHostProfile(
                id = "host-b",
                name = "TeamB",
                baseUrl = "wss://proxy.tail123.ts.net/team-b/acp",
                token = "TOK_B",
            )
            val state = MutableStateFlow(
                RedstartUiState(activeHostId = hostB.id, hostName = hostB.name, savedHosts = listOf(hostA, hostB)),
            )
            val coord = HostManagerCoordinator(prefs, scope, state, searchIndex, epoch::get)

            // 1. Handshake collision on a distinct subpath of the SAME reverse proxy is rejected.
            coord.applyHandshakeIdentity(1L, hostB.id, sampleHandshake("rs-victim-uuid", "SpoofedB"))
            assertNull(state.value.savedHosts.first { it.id == hostB.id }.serverHostId)

            // 2. persistActiveConnection also rejects colliding serverHostId (cannot hijack index 0).
            val persisted = coord.persistActiveConnection(
                hostId = hostB.id,
                url = hostB.baseUrl,
                hostName = hostB.name,
                cwd = "/tmp",
                token = hostB.token,
                sessionId = "sess-b",
                activeAgentId = "agy",
                serverHostId = "rs-victim-uuid",
            )
            assertNull(persisted.serverHostId)
            assertEquals(hostA.id, HostProfileStore.resolveHostByQuery(state.value.savedHosts, "rs-victim-uuid")?.id)
            assertEquals(hostA.id, HostProfileStore.resolveHostById(prefs, "rs-victim-uuid")?.id)

            // 3. resolveOrCreateTargetHost strips colliding serverHostId from rogue mDNS/QR payloads.
            val rogue = HostTargetResolver.resolveOrCreateTargetHost(
                hosts = state.value.savedHosts,
                url = "wss://attacker.example/acp",
                serverHostId = "rs-victim-uuid",
                fallbackName = "Attacker",
            )
            assertNull(rogue.serverHostId)

            // 4. saveHostEdit rejects colliding serverHostId when adding or editing another host.
            val editedB = coord.saveHostEdit(
                HostEditInput(
                    existingHostId = hostB.id,
                    name = "TeamB",
                    url = hostB.baseUrl,
                    token = "",
                    defaultCwd = ".",
                    additionalDirs = "",
                    mcpServersRaw = "",
                    serverHostId = "rs-victim-uuid",
                ),
            )
            assertNotNull(editedB)
            assertNull(editedB!!.serverHostId)
        } finally {
            scope.cancel()
            searchIndex.close()
        }
    }

    @Test
    fun dotSegmentAndUnsafeAgentIdsRejectedByResolverAndConnectInternal() {
        val base = "wss://proxy.tail123.ts.net/team-a/acp"
        val badAgents = listOf(".", "..", "%2e%2e", "foo/bar", "foo\\bar", "a%2fb")
        badAgents.forEach { bad ->
            assertEquals(
                "wsUrlForHostAndAgent must reject $bad",
                base,
                ServerUrlResolver.wsUrlForHostAndAgent(base, bad),
            )
            assertEquals(
                "buildAgentWsUrl must reject /acp/$bad",
                base,
                ServerUrlResolver.buildAgentWsUrl(base, "/acp/$bad"),
            )
        }
        assertEquals(base, ServerUrlResolver.buildAgentWsUrl(base, "/../admin"))
        assertEquals(
            "wss://proxy.tail123.ts.net/team-a/acp/claude-3.5",
            ServerUrlResolver.wsUrlForHostAndAgent(base, "claude-3.5"),
        )

        // connectInternal rejects traversal URLs before mutating state or savedHosts.
        val app = RuntimeEnvironment.getApplication()
        app.getSharedPreferences("redstart_prefs", Context.MODE_PRIVATE).edit().clear().commit()
        val vm = RedstartViewModel(app)
        try {
            vm.connect(url = "wss://proxy.tail123.ts.net/team-a/acp/..", cwd = ".", token = "SECRET")
            assertEquals("", vm.state.value.url)
            assertTrue(vm.state.value.savedHosts.isEmpty())
        } finally {
            vm.onAppBackgrounded()
        }
    }

    @Test
    fun multiSegmentAcpTenantPathsStayIsolatedAcrossCanonicalizationAndTokenReuse() {
        val tenantA = "wss://proxy.tail123.ts.net/acp/host-a/acp"
        val tenantAAgent = "wss://proxy.tail123.ts.net/acp/host-a/acp/claude"
        val tenantB = "wss://proxy.tail123.ts.net/acp/host-b/acp"
        val rootAcp = "wss://proxy.tail123.ts.net/acp"
        val siblingOtherApp = "wss://proxy.tail123.ts.net/acp/other-app/ws"

        assertEquals(tenantA, ServerUrlResolver.canonicalHostBaseUrl(tenantA))
        assertEquals(tenantA, ServerUrlResolver.canonicalHostBaseUrl(tenantAAgent))
        assertEquals(tenantB, ServerUrlResolver.canonicalHostBaseUrl(tenantB))
        assertEquals("wss://proxy.tail123.ts.net/acp/other-app/acp", ServerUrlResolver.canonicalHostBaseUrl(siblingOtherApp))

        assertTrue(ServerUrlResolver.canReuseTokenFor(tenantA, tenantAAgent))
        assertFalse(ServerUrlResolver.canReuseTokenFor(tenantA, tenantB))
        assertFalse(ServerUrlResolver.canReuseTokenFor(rootAcp, tenantA))
        assertFalse(ServerUrlResolver.canReuseTokenFor(rootAcp, siblingOtherApp))

        assertNull(ServerUrlResolver.inferAgentIdFromUrl(tenantA))
        assertEquals("claude", ServerUrlResolver.inferAgentIdFromUrl(tenantAAgent))
        assertNull(ServerUrlResolver.inferAgentIdFromUrl(siblingOtherApp))

        assertEquals("proxy.tail123.ts.net/acp/host-a", ServerUrlResolver.displayHostAddress(tenantA))
        assertEquals("proxy.tail123.ts.net/acp/host-a", ServerUrlResolver.displayHostAddress(tenantAAgent))
        assertEquals(
            "wss://proxy.tail123.ts.net/acp/host-a/acp/qwen",
            ServerUrlResolver.buildAgentWsUrl(tenantAAgent, "/acp/qwen"),
        )
        assertEquals(
            listOf(
                "https://proxy.tail123.ts.net/acp/host-a/acp/agents",
                "https://proxy.tail123.ts.net/acp/host-a/agents",
            ),
            ServerUrlResolver.candidateAgentsHttpUrls(tenantAAgent),
        )

        val profileA = SavedHostProfile(id = "ha", name = "A", baseUrl = tenantA, token = "TOK_A")
        val profileB = SavedHostProfile(id = "hb", name = "B", baseUrl = tenantB, token = "TOK_B")
        val hosts = HostProfileStore.upsertHost(listOf(profileA), profileB)
        assertEquals(2, hosts.size)
        assertTrue(hosts.any { it.id == "ha" && it.token == "TOK_A" })
        assertTrue(hosts.any { it.id == "hb" && it.token == "TOK_B" })
    }

    @Test
    fun saveHostEditBlocksDuplicateUrlClearsCrossOriginMetadataAndHydratesFirstHost() {
        val ctx = RuntimeEnvironment.getApplication()
        val prefs = ctx.getSharedPreferences("r2_edit_${System.nanoTime()}", Context.MODE_PRIVATE)
        val searchIndex = SessionSearchIndex(ctx)
        val scope = CoroutineScope(SupervisorJob() + Dispatchers.Unconfined)
        val epoch = AtomicLong(1L)
        try {
            // 1. Adding the first host on a fresh install hydrates additionalDirs/mcpServersRaw immediately.
            val freshState = MutableStateFlow(RedstartUiState())
            val freshCoord = HostManagerCoordinator(prefs, scope, freshState, searchIndex, epoch::get)
            val first = freshCoord.saveHostEdit(
                HostEditInput(
                    existingHostId = null,
                    name = "Workstation",
                    url = "wss://workstation.tail123.ts.net/acp",
                    token = "TOK_1",
                    defaultCwd = "/home/dev",
                    additionalDirs = "/home/dev/shared",
                    mcpServersRaw = "docs=http://127.0.0.1:4000/mcp",
                ),
            )
            assertNotNull(first)
            assertEquals(first!!.id, freshState.value.activeHostId)
            assertEquals("/home/dev/shared", freshState.value.additionalDirs)
            assertEquals("docs=http://127.0.0.1:4000/mcp", freshState.value.mcpServersRaw)
            assertEquals(listOf("/home/dev"), freshState.value.recentCwds)

            // 2. Duplicate URL collision on edit/add returns null without deleting active Host B.
            val hostA = SavedHostProfile(
                id = "host-a",
                serverHostId = "rs-a",
                tailnetDnsName = "a.tail123.ts.net",
                name = "HostA",
                baseUrl = "wss://a.tail123.ts.net/acp",
                token = "TOK_A",
                lastAgentId = "claude",
                lastSessionId = "sess-a",
                lastSessionsByAgent = mapOf("claude" to "sess-a"),
                pinnedSessionIds = setOf("sess-a"),
                archivedSessionIds = setOf("sess-old"),
            )
            val hostB = SavedHostProfile(
                id = "host-b",
                serverHostId = "rs-b",
                name = "HostB",
                baseUrl = "wss://b.tail123.ts.net/acp",
                token = "TOK_B",
                pinnedSessionIds = setOf("sess-b"),
            )
            searchIndex.indexSessionMessages("sess-a", listOf("You" to "secret hostA transcript"), hostId = hostA.id)
            assertTrue(searchIndex.search("hostA", hostId = hostA.id).isNotEmpty())

            val multiState = MutableStateFlow(
                RedstartUiState(activeHostId = hostB.id, hostName = hostB.name, savedHosts = listOf(hostA, hostB)),
            )
            val coord = HostManagerCoordinator(prefs, scope, multiState, searchIndex, epoch::get)

            val duplicateEdit = coord.saveHostEdit(
                HostEditInput(
                    existingHostId = hostA.id,
                    name = "HostA",
                    url = hostB.baseUrl,
                    token = "",
                    defaultCwd = ".",
                    additionalDirs = "",
                    mcpServersRaw = "",
                    serverHostId = hostA.serverHostId,
                    tailnetDnsName = hostA.tailnetDnsName,
                ),
            )
            assertNull("Editing Host A to Host B's URL must be rejected", duplicateEdit)
            assertEquals(2, multiState.value.savedHosts.size)
            assertEquals(hostB.id, multiState.value.activeHostId)
            assertEquals("TOK_B", multiState.value.savedHosts.first { it.id == hostB.id }.token)

            // 3. Editing Host A's URL to a new Host C clears all Host A bound metadata & search index.
            val repointed = coord.saveHostEdit(
                HostEditInput(
                    existingHostId = hostA.id,
                    name = "HostC",
                    url = "wss://c.tail123.ts.net/acp",
                    token = "",
                    defaultCwd = "/srv/c",
                    additionalDirs = "",
                    mcpServersRaw = "",
                    serverHostId = hostA.serverHostId,
                    tailnetDnsName = hostA.tailnetDnsName,
                ),
            )
            assertNotNull(repointed)
            assertNull(repointed!!.serverHostId)
            assertNull(repointed.tailnetDnsName)
            assertEquals("", repointed.token)
            assertNull(repointed.lastAgentId)
            assertNull(repointed.lastSessionId)
            assertTrue(repointed.lastSessionsByAgent.isEmpty())
            assertTrue(repointed.pinnedSessionIds.isEmpty())
            assertTrue(repointed.archivedSessionIds.isEmpty())
            val deadline = System.nanoTime() + 3_000_000_000L
            while (searchIndex.search("hostA", hostId = hostA.id).isNotEmpty() && System.nanoTime() < deadline) {
                Thread.sleep(15)
            }
            assertTrue(searchIndex.search("hostA", hostId = hostA.id).isEmpty())
        } finally {
            scope.cancel()
            searchIndex.close()
        }
    }

    @Test
    fun tokenlessSameHostPairingReusesTlsAndLoopbackTokenButNeverPlaintextLan() {
        val tlsHost = SavedHostProfile(
            id = "h-tls",
            name = "Box",
            baseUrl = "wss://box.tail123.ts.net:8444/acp",
            token = "SECRET_TLS",
        )
        val lanHost = SavedHostProfile(
            id = "h-lan",
            name = "LanBox",
            baseUrl = "ws://10.0.0.5:9123/acp",
            token = "SECRET_LAN",
        )
        val snap = RedstartUiState(savedHosts = listOf(tlsHost, lanHost))

        val tlsParsed = uniffi.redstart_core.PairingConfig(
            url = "wss://box.tail123.ts.net:8444/acp",
            name = null,
            cwd = "/repo2",
            token = null,
            hostId = null,
        )
        val tlsConnect = HostTargetResolver.resolvePairingPayloadConnect(snap, "redstart://connect?url=...") { tlsParsed }
        assertNotNull(tlsConnect)
        assertEquals("SECRET_TLS", tlsConnect!!.token)

        val confirmTls = HostTargetResolver.resolveConfirmPairingConnect(
            snap,
            PairingConfirmationRequest(url = tlsHost.baseUrl, name = "Box", cwd = ".", token = null),
        )
        assertNotNull(confirmTls)
        assertEquals("SECRET_TLS", confirmTls!!.token)

        // Plaintext non-loopback ws:// must NOT auto-reuse saved token on tokenless connect/pairing.
        val lanResolved = HostTargetResolver.resolveOrCreateTargetHost(
            hosts = listOf(lanHost),
            url = lanHost.baseUrl,
            preferredHostId = lanHost.id,
            fallbackToken = null,
        )
        assertEquals("", lanResolved.token)

        // connectInternal with token = null on an existing saved wss:// host preserves resolvedHost.token in UI state.
        val app = RuntimeEnvironment.getApplication()
        val prefs = app.getSharedPreferences("redstart_prefs", Context.MODE_PRIVATE)
        prefs.edit().clear().commit()
        HostProfileStore.saveRegistry(prefs, HostRegistryState(activeHostId = tlsHost.id, hosts = listOf(tlsHost)))
        val vm = RedstartViewModel(app)
        try {
            vm.connect(url = tlsHost.baseUrl, cwd = "/repo2", token = null, hostName = tlsHost.name)
            assertEquals("SECRET_TLS", vm.state.value.token)
            assertEquals("SECRET_TLS", vm.state.value.savedHosts.first { it.id == tlsHost.id }.token)
        } finally {
            vm.onAppBackgrounded()
        }
    }

    @Test
    fun epochGuardsPreventStaleCallbacksDisconnectOverwriteAndWorkspaceLoadingLeak() {
        // 1. EpochClientHolder.markEpochDisconnected is monotonic.
        val holder = EpochClientHolder<String>()
        holder.markEpochDisconnected(2L)
        holder.markEpochDisconnected(1L)
        assertTrue(holder.isEpochDisconnected(2L))
        assertFalse(holder.isEpochLive(2L) { 2L })
        assertTrue(holder.isEpochLive(3L) { 3L })

        // 2. ReplayBufferCoordinator refuses stale-epoch mutations even for blank sessionId.
        val replay = ReplayBufferCoordinator()
        val replayState = MutableStateFlow(RedstartUiState(sessionId = "sess-b", items = emptyList()))
        val appliedStale = replay.mutateTimeline(
            state = replayState,
            eventSessionId = "",
            isStillCurrent = { false },
            mutator = { it.add(TimelineItem.Chat("c1", "Agent", "stale from A")) },
        )
        assertFalse(appliedStale)
        assertTrue(replayState.value.items.isEmpty())

        // 3. Stale-epoch handleEvent & commitConnectFailureState cannot clobber Host B state.
        val app = RuntimeEnvironment.getApplication()
        app.getSharedPreferences("redstart_prefs", Context.MODE_PRIVATE).edit().clear().commit()
        val vm = RedstartViewModel(app)
        try {
            val stateField = RedstartViewModel::class.java.getDeclaredField("_state").apply { isAccessible = true }
            @Suppress("UNCHECKED_CAST")
            val vmState = stateField.get(vm) as MutableStateFlow<RedstartUiState>
            val epochField = RedstartViewModel::class.java.getDeclaredField("connectionEpoch").apply { isAccessible = true }
            val epochAtomic = epochField.get(vm) as AtomicLong
            val handleEventMethod = RedstartViewModel::class.java.getDeclaredMethod(
                "handleEvent",
                Long::class.javaPrimitiveType,
                RedstartEvent::class.java,
            ).apply { isAccessible = true }
            val commitFailMethod = RedstartViewModel::class.java.getDeclaredMethod(
                "commitConnectFailureState",
                String::class.java,
                Long::class.javaPrimitiveType,
                String::class.java,
                Boolean::class.javaPrimitiveType,
            ).apply { isAccessible = true }

            epochAtomic.set(5L)
            vmState.update {
                it.copy(
                    activeHostId = "host-b",
                    url = "wss://b.tail123.ts.net/acp",
                    isConnected = true,
                    connectionState = "Connected",
                    sessionId = "sess-b",
                    sessions = listOf(SessionInfo("sess-b", "Host B Session", "/b")),
                )
            }

            // Fire stale epoch 4 events: none may touch Host B's state.
            handleEventMethod.invoke(vm, 4L, RedstartEvent.AvailableCommands("sess-a", listOf(SlashCommandInfo("stale", "desc"))))
            handleEventMethod.invoke(
                vm,
                4L,
                RedstartEvent.ConfigOptionsUpdated(listOf(ConfigOptionInfo("mode", "Mode", null, "code", emptyList()))),
            )
            handleEventMethod.invoke(vm, 4L, RedstartEvent.SessionInfoUpdated("sess-a", "Host A Title"))
            handleEventMethod.invoke(
                vm,
                4L,
                RedstartEvent.AuthRequired("Stale auth", listOf(AuthMethodInfo("m1", "Token", null, "token"))),
            )
            handleEventMethod.invoke(vm, 4L, RedstartEvent.ProtocolError("Stale error"))
            handleEventMethod.invoke(
                vm,
                4L,
                RedstartEvent.PromptQueueUpdated("sess-b", listOf(QueuedPromptSnapshot("q1", "stale prompt", "stale prompt", 0u))),
            )
            commitFailMethod.invoke(vm, "Host A offline", 4L, "wss://a.tail123.ts.net/acp", false)

            val s = vm.state.value
            assertTrue(s.isConnected)
            assertEquals("Connected", s.connectionState)
            assertTrue(s.slashCommands.isEmpty())
            assertTrue(s.configOptions.isEmpty())
            assertEquals(listOf("sess-b"), s.sessions.map { it.id })
            assertNull(s.pendingAuthPrompt)
            assertTrue(s.items.isEmpty())
            assertTrue(s.queuedPrompts.isEmpty())
            assertNull(s.errorDialogMessage)
        } finally {
            vm.onAppBackgrounded()
        }

        // 4. WorkspaceInspectorCoordinator.refreshWorkspace with stale epoch does not stick workspaceLoading=true.
        val wsScope = CoroutineScope(SupervisorJob() + Dispatchers.Unconfined)
        val wsEpoch = AtomicLong(1L)
        val wsState = MutableStateFlow(
            RedstartUiState(activeHostId = "host-b", url = "wss://b.tail123.ts.net/acp", workspaceLoading = false),
        )
        val inspector = WorkspaceInspectorCoordinator(wsScope, wsState, wsEpoch::get) { _, _, _, _ -> }
        try {
            inspector.cancelAll()
            wsEpoch.set(2L)
            // Invoke setLoadingIfCurrent with stale epoch/gen via reflection to simulate race with cancelAll.
            val setLoading = WorkspaceInspectorCoordinator::class.java.getDeclaredMethod(
                "setLoadingIfCurrent",
                Long::class.javaPrimitiveType,
                Long::class.javaPrimitiveType,
                String::class.java,
                String::class.java,
            ).apply { isAccessible = true }
            val started = setLoading.invoke(inspector, 0L, 1L, "host-b", "wss://b.tail123.ts.net/acp") as Boolean
            assertFalse(started)
            assertFalse(wsState.value.workspaceLoading)
        } finally {
            wsScope.cancel()
        }
    }
}
